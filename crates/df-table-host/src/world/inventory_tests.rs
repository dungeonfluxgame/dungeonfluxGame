//! Tests of the standard inventory: the pure rules, every route, every typed error, the transfer's
//! atomicity, the judged path, the stored shape and many owners.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::inventory::cli::{InventoryCommand, parse as parse_inventory};
use super::inventory::request::{
    Changed, History, InventoryError, InventoryReply, InventoryView, OwnerList, Priced,
};
use super::inventory::routes::path;
use super::inventory::{
    ChangeKind, GainContext, GainSource, Inventory, InventoryChange, InventoryDelta, InventoryItem,
    InventoryReason, ItemCount, ItemUse, Judged, OwnerKind, SCHEMA, apply_changes, change_of,
    entries_token, inventory_of, judge_deltas, sheet_name, take_judged_changes, transfer,
};
use crate::command::{CommandError, split_words};
use crate::dev_client::{get_json, post_json};
use crate::dev_http::{DevReply, RouteError};
use crate::test_support::{Running, STARTER_FILES, start};

fn item(id: &str, count: u64) -> InventoryItem {
    InventoryItem {
        id: id.to_owned(),
        name: id.replace('_', " "),
        look: format!("the {id} as it looks"),
        usage: ItemUse::Consumed,
        count,
        price_cp: None,
        coin: None,
    }
}

fn inventory(owner: &str, kind: OwnerKind, items: &[(&str, u64)]) -> Inventory {
    let items = items.iter().map(|(id, count)| item(id, *count)).collect();
    Inventory::new(owner, kind, items).expect("a valid inventory")
}

fn consume(id: &str, count: u64) -> InventoryChange {
    InventoryChange::Consume {
        item: id.to_owned(),
        count,
        why: "used".to_owned(),
    }
}

fn remove(id: &str, count: u64) -> InventoryChange {
    InventoryChange::Remove {
        item: id.to_owned(),
        count,
        why: String::new(),
    }
}

fn add(id: &str, count: u64) -> InventoryChange {
    InventoryChange::Add {
        item: id.to_owned(),
        count,
        name: None,
        look: None,
        usage: None,
        price_cp: None,
        why: String::new(),
    }
}

fn counts(inventory: &Inventory) -> Vec<(&str, u64)> {
    inventory
        .items
        .iter()
        .map(|item| (item.id.as_str(), item.count))
        .collect()
}

#[test]
fn closed_keys_are_their_serde_names() {
    for kind in OwnerKind::ALL {
        assert_eq!(json!(kind), json!(kind.key()));
        assert_eq!(OwnerKind::from_key(kind.key()), Some(kind));
    }
    for kind in ChangeKind::ALL {
        assert_eq!(json!(kind), json!(kind.key()));
        assert_eq!(ChangeKind::from_key(kind.key()), Some(kind));
    }
    assert_eq!(OwnerKind::from_key("bank"), None);
}

#[test]
fn an_inventory_is_checked_when_it_is_made() {
    let word = |id: &str, name: &str, look: &str| InventoryItem {
        id: id.to_owned(),
        name: name.to_owned(),
        look: look.to_owned(),
        usage: ItemUse::Consumed,
        count: 1,
        price_cp: None,
        coin: None,
    };
    let make = |owner: &str, items: Vec<InventoryItem>| {
        Inventory::new(owner, OwnerKind::Character, items).unwrap_err()
    };
    assert!(matches!(
        make("Danny", vec![]),
        InventoryError::InvalidOwner { .. }
    ));
    assert!(matches!(
        make("", vec![]),
        InventoryError::InvalidOwner { .. }
    ));
    assert!(matches!(
        make("danny", vec![word("Easel", "easel", "pale")]),
        InventoryError::InvalidItem { .. }
    ));
    let twice = vec![
        word("easel", "easel", "pale"),
        word("easel", "easel", "pale"),
    ];
    assert_eq!(
        make("danny", twice),
        InventoryError::DuplicateItem {
            item: "easel".to_owned()
        }
    );
    assert_eq!(
        make("danny", vec![word("easel", " ", "pale")]),
        InventoryError::MissingWords {
            item: "easel".to_owned()
        }
    );
    let mut stored = inventory("danny", OwnerKind::Character, &[("easel", 1)]);
    stored.schema = SCHEMA + 1;
    assert_eq!(
        stored.check(),
        Err(InventoryError::InvalidSchema { schema: SCHEMA + 1 })
    );
}

#[test]
fn a_batch_is_taken_whole_with_each_change_as_it_came_to() {
    let before = inventory("danny", OwnerKind::Character, &[("ochre", 3), ("rags", 5)]);
    assert_eq!(
        apply_changes(
            &before,
            &[consume("ochre", 2), add("rags", 4), remove("ochre", 1)]
        )
        .unwrap_err(),
        InventoryError::DuplicateItem {
            item: "ochre".to_owned()
        }
    );

    let (after, applied) = apply_changes(&before, &[consume("ochre", 2), add("rags", 4)]).unwrap();
    assert_eq!(counts(&after), [("ochre", 1), ("rags", 9)]);
    assert_eq!(
        applied
            .iter()
            .map(|taken| (taken.item.as_str(), taken.kind, taken.before, taken.after))
            .collect::<Vec<_>>(),
        [
            ("ochre", ChangeKind::Consume, 3, 1),
            ("rags", ChangeKind::Add, 5, 9)
        ]
    );
    assert_eq!(
        counts(&before),
        [("ochre", 3), ("rags", 5)],
        "the input is untouched"
    );
}

#[test]
fn every_refusal_of_a_change_is_typed_and_changes_nothing() {
    let danny = inventory(
        "danny",
        OwnerKind::Character,
        &[("ochre", 3), ("canvas", 0)],
    );
    let refused = |changes: &[InventoryChange]| apply_changes(&danny, changes).unwrap_err();
    assert_eq!(refused(&[]), InventoryError::EmptyBatch);
    assert_eq!(
        refused(&[consume("lute", 1)]),
        InventoryError::UnknownItem {
            owner: "danny".to_owned(),
            item: "lute".to_owned()
        }
    );
    assert_eq!(
        refused(&[consume("ochre", 4)]),
        InventoryError::Insufficient {
            owner: "danny".to_owned(),
            item: "ochre".to_owned(),
            have: 3,
            asked: 4
        }
    );
    assert_eq!(
        refused(&[remove("canvas", 1)]).key(),
        "insufficient",
        "an item at zero cannot go below it"
    );
    assert_eq!(
        refused(&[consume("ochre", 0)]),
        InventoryError::ZeroCount {
            item: "ochre".to_owned()
        }
    );
    assert_eq!(refused(&[consume("Ochre", 1)]).key(), "invalid_item");
    assert_eq!(
        refused(&[consume("ochre", 1), add("ochre", 1)]).key(),
        "duplicate_item"
    );
    assert_eq!(
        refused(&[add("ochre", u64::MAX)]),
        InventoryError::Overflow {
            owner: "danny".to_owned(),
            item: "ochre".to_owned()
        }
    );
    assert_eq!(refused(&[add("brush", 1)]).key(), "missing_words");
    // One bad change anywhere in a batch refuses the rest too.
    assert_eq!(
        refused(&[consume("ochre", 1), consume("ochre_2", 1)]).key(),
        "unknown_item"
    );
    // A new item comes with its words, and an item that is held keeps its own.
    let new = InventoryChange::Add {
        item: "brush".to_owned(),
        count: 2,
        name: Some("brush".to_owned()),
        look: Some("splayed bristles".to_owned()),
        usage: Some(ItemUse::Kept),
        price_cp: None,
        why: "bought".to_owned(),
    };
    let (after, _) = apply_changes(&danny, &[new]).unwrap();
    assert_eq!(after.item("brush").map(|brush| brush.count), Some(2));
    assert_eq!(
        after.item("brush").map(|brush| brush.usage),
        Some(ItemUse::Kept)
    );
    // An item that reaches zero stays listed.
    let (after, _) = apply_changes(&danny, &[consume("ochre", 3)]).unwrap();
    assert_eq!(after.item("ochre").map(|ochre| ochre.count), Some(0));
    assert_eq!(after.held().count(), 0);
}

#[test]
fn a_transfer_changes_both_sides_or_neither() {
    let giver = inventory("danny", OwnerKind::Character, &[("ochre", 3), ("rags", 1)]);
    let shop = inventory("baker", OwnerKind::Shop, &[("rags", 2)]);
    let (giver_after, shop_after, applied) = transfer(&giver, &shop, ("ochre", 2), "sold").unwrap();
    assert_eq!(counts(&giver_after), [("ochre", 1), ("rags", 1)]);
    assert_eq!(counts(&shop_after), [("rags", 2), ("ochre", 2)]);
    assert_eq!(
        shop_after.item("ochre").map(|ochre| ochre.look.as_str()),
        Some("the ochre as it looks"),
        "the receiver gains the item with the giver's words"
    );
    assert_eq!(
        applied
            .iter()
            .map(|taken| (taken.owner.as_str(), taken.kind))
            .collect::<Vec<_>>(),
        [
            ("danny", ChangeKind::TransferOut),
            ("baker", ChangeKind::TransferIn)
        ]
    );
    assert_eq!(
        transfer(&giver, &giver, ("ochre", 1), "").unwrap_err(),
        InventoryError::SameOwner {
            owner: "danny".to_owned()
        }
    );
    assert_eq!(
        transfer(&giver, &shop, ("ochre", 4), "").unwrap_err().key(),
        "insufficient"
    );
    assert_eq!(
        transfer(&giver, &shop, ("lute", 1), "").unwrap_err().key(),
        "unknown_item"
    );
    assert_eq!(
        transfer(&giver, &shop, ("ochre", 0), "").unwrap_err().key(),
        "zero_count"
    );
    let huge = inventory("baker", OwnerKind::Shop, &[("ochre", u64::MAX)]);
    assert_eq!(
        transfer(&giver, &huge, ("ochre", 1), "").unwrap_err().key(),
        "overflow",
        "a receiver that cannot take it refuses the whole transfer"
    );
}

fn delta(item: &str, change: i64, reason: InventoryReason) -> InventoryDelta {
    InventoryDelta {
        item: item.to_owned(),
        change,
        reason: Some(reason),
        why: "the line shows it".to_owned(),
        name: None,
        look: None,
        usage: None,
        source: None,
        paid_with: Vec::new(),
        made_from: Vec::new(),
        place_thing: None,
        giver: None,
        what_happened: Some("it happened in the line".to_owned()),
        to: None,
    }
}

#[test]
fn a_judged_delta_is_a_gain_a_loss_a_removal_or_nothing_by_its_reason() {
    use InventoryReason::{Broken, Gained, GivenAway, Lost, Sold, UsedUp, WornOut};
    let change = |delta: &InventoryDelta| change_of(delta).unwrap().unwrap();
    assert!(matches!(
        change(&delta("rags", 3, Gained)),
        InventoryChange::Add { count: 3, .. }
    ));
    assert!(matches!(
        change(&delta("ochre", -2, UsedUp)),
        InventoryChange::Consume { count: 2, .. }
    ));
    for reason in [Sold, WornOut, Broken, Lost, GivenAway] {
        assert!(
            matches!(
                change(&delta("brush", -1, reason)),
                InventoryChange::Remove { count: 1, .. }
            ),
            "{reason:?} takes the item away without using it up"
        );
    }
    assert_eq!(change_of(&delta("canvas", 0, UsedUp)), Ok(None));
    assert!(matches!(
        change(&delta("ochre", i64::MIN, UsedUp)),
        InventoryChange::Consume {
            count: 9_223_372_036_854_775_808,
            ..
        }
    ));
    // A reason that does not fit the direction is refused.
    for bad in [
        delta("ochre", -1, Gained),
        delta("ochre", 1, UsedUp),
        delta("ochre", 1, Lost),
    ] {
        assert_eq!(
            change_of(&bad),
            Err(InventoryError::InvalidReason {
                item: "ochre".to_owned()
            })
        );
    }
    assert_eq!(sheet_name("danny", "easel"), "item-danny-easel.png");
}

#[test]
fn a_kept_item_is_never_used_up_but_leaves_by_a_removal() {
    let mut easel = item("easel", 1);
    easel.usage = ItemUse::Kept;
    let mut brushes = item("brushes", 5);
    brushes.usage = ItemUse::Kept;
    let danny = Inventory::new(
        "danny",
        OwnerKind::Character,
        vec![easel, brushes, item("ochre", 3)],
    )
    .unwrap();
    assert_eq!(
        apply_changes(&danny, &[consume("easel", 1)]).unwrap_err(),
        InventoryError::KeptItem {
            owner: "danny".to_owned(),
            item: "easel".to_owned()
        }
    );
    assert_eq!(
        apply_changes(&danny, &[consume("ochre", 1), consume("brushes", 1)])
            .unwrap_err()
            .key(),
        "kept_item",
        "one kept item in a batch refuses the batch"
    );
    // Wearing out, breaking, losing and giving away are removals, which a kept item allows.
    let (after, applied) =
        apply_changes(&danny, &[remove("brushes", 2), consume("ochre", 1)]).unwrap();
    assert_eq!(counts(&after), [("easel", 1), ("brushes", 3), ("ochre", 2)]);
    assert_eq!(applied[0].kind, ChangeKind::Remove);
    assert_eq!(
        apply_changes(&danny, &[remove("easel", 2)])
            .unwrap_err()
            .key(),
        "insufficient",
        "a kept item cannot go below zero either"
    );
    // A transfer gives the receiver the item with its use.
    let shop = inventory("baker", OwnerKind::Shop, &[]);
    let (_, shop_after, _) = transfer(&danny, &shop, ("brushes", 1), "sold").unwrap();
    assert_eq!(
        shop_after.item("brushes").map(|item| item.usage),
        Some(ItemUse::Kept)
    );
    assert_eq!(ItemUse::from_key("kept"), Some(ItemUse::Kept));
    assert_eq!(json!(ItemUse::Kept), json!("kept"));
    assert_eq!(ItemUse::default(), ItemUse::Consumed);
}

#[test]
fn closed_reasons_are_their_serde_names() {
    for reason in InventoryReason::ALL {
        assert_eq!(json!(reason), json!(reason.key()));
        assert_eq!(InventoryReason::from_key(reason.key()), Some(reason));
    }
    for usage in ItemUse::ALL {
        assert_eq!(json!(usage), json!(usage.key()));
    }
    assert_eq!(InventoryReason::from_key("stolen"), None);
}

async fn host() -> Running {
    start(&STARTER_FILES).await
}

async fn post<B: Serialize, T: DeserializeOwned>(
    host: &Running,
    address: &str,
    body: B,
) -> InventoryReply<T> {
    post_json(
        host.port,
        address,
        &crate::test_support::keyed(address, &body),
    )
    .await
    .unwrap()
}

async fn read<T: DeserializeOwned>(host: &Running, address: &str) -> InventoryReply<T> {
    get_json(host.port, address).await.unwrap()
}

fn done<T: std::fmt::Debug>(reply: InventoryReply<T>) -> T {
    match reply {
        DevReply::Done { value } => value,
        DevReply::Rejected { error, message } => panic!("refused: {error:?} {message}"),
    }
}

fn refusal<T: std::fmt::Debug>(reply: InventoryReply<T>) -> InventoryError {
    match reply {
        DevReply::Done { value } => panic!("done: {value:?}"),
        DevReply::Rejected { error, .. } => error,
    }
}

async fn seed(host: &Running, owner: &str, kind: &str, items: &[(&str, u64)]) -> Changed {
    let items: Vec<Value> = items
        .iter()
        .map(|(id, count)| json!(item(id, *count)))
        .collect();
    done(
        post(
            host,
            path::INVENTORY_SET,
            json!({"owner": owner, "kind": kind, "items": items}),
        )
        .await,
    )
}

async fn owner_view(host: &Running, owner: &str) -> InventoryReply<InventoryView> {
    read(host, &format!("{}?owner={owner}", path::INVENTORY_OWNER)).await
}

async fn held(host: &Running, owner: &str) -> Vec<(String, u64)> {
    done(owner_view(host, owner).await)
        .inventory
        .items
        .into_iter()
        .map(|item| (item.id, item.count))
        .collect()
}

fn lines(host: &Running) -> Vec<String> {
    host.state
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|line| line.text)
        .filter(|text| text.starts_with("WORLD"))
        .collect()
}

#[tokio::test]
async fn owners_of_every_kind_are_set_listed_and_read() {
    let host = host().await;
    assert!(
        done(read::<OwnerList>(&host, path::INVENTORY).await)
            .owners
            .is_empty()
    );
    seed(&host, "danny", "character", &[("ochre", 3), ("rags", 2)]).await;
    seed(&host, "party-stash", "party", &[("rope", 1)]).await;
    seed(&host, "chest", "container", &[]).await;
    seed(&host, "baker", "shop", &[("loaf", 12)]).await;

    let list = done(read::<OwnerList>(&host, path::INVENTORY).await);
    let summary: Vec<_> = list
        .owners
        .iter()
        .map(|owner| (owner.owner.as_str(), owner.kind, owner.items, owner.units))
        .collect();
    assert_eq!(
        summary,
        [
            ("baker", OwnerKind::Shop, 1, 12),
            ("chest", OwnerKind::Container, 0, 0),
            ("danny", OwnerKind::Character, 2, 5),
            ("party-stash", OwnerKind::Party, 1, 1),
        ],
        "in id order, with what each holds"
    );

    let view = done(owner_view(&host, "danny").await);
    assert_eq!(view.inventory.schema, SCHEMA);
    assert_eq!(view.inventory.kind, OwnerKind::Character);
    // The page's list panel: a loot row for each item held, with its count as the server words it.
    let rows: Vec<_> = view
        .ledger
        .items
        .iter()
        .map(|row| (row.id.as_str(), row.name.as_str(), row.quantity.as_deref()))
        .collect();
    assert_eq!(
        rows,
        [("ochre", "ochre", Some("x3")), ("rags", "rags", Some("x2"))]
    );

    // Setting again replaces the whole inventory and may change the kind.
    seed(&host, "danny", "party", &[("ochre", 1)]).await;
    assert_eq!(held(&host, "danny").await, [("ochre".to_owned(), 1)]);
    let again = done(read::<OwnerList>(&host, path::INVENTORY).await);
    assert_eq!(again.owners.len(), 4, "an owner is listed once");
    assert!(
        lines(&host).contains(&"WORLD inventory_set owner=chest kind=container items=0".to_owned())
    );
}

#[tokio::test]
async fn add_remove_consume_and_batch_change_one_owner() {
    let host = host().await;
    seed(&host, "danny", "character", &[("ochre", 3), ("rags", 2)]).await;

    let changed: Changed = done(
        post(
            &host,
            path::INVENTORY_CONSUME,
            json!({"owner": "danny", "item": "ochre", "count": 2, "why": "sky"}),
        )
        .await,
    );
    assert_eq!(
        (
            changed.applied[0].kind,
            changed.applied[0].before,
            changed.applied[0].after
        ),
        (ChangeKind::Consume, 3, 1)
    );
    assert_eq!(
        changed.owners[0].ledger.items[0].quantity.as_deref(),
        Some("x1")
    );

    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_ADD,
            json!({"owner": "danny", "item": "brush", "count": 2,
                "name": "brush", "look": "splayed bristles", "why": "bought"}),
        )
        .await,
    );
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_REMOVE,
            json!({"owner": "danny", "item": "rags", "count": 2}),
        )
        .await,
    );
    assert_eq!(
        held(&host, "danny").await,
        [
            ("ochre".to_owned(), 1),
            ("rags".to_owned(), 0),
            ("brush".to_owned(), 2)
        ]
    );

    // A batch is all or none.
    let refused = refusal::<Changed>(
        post(
            &host,
            path::INVENTORY_BATCH,
            json!({"owner": "danny", "changes": [
                {"op": "add", "item": "ochre", "count": 5},
                {"op": "consume", "item": "brush", "count": 3}
            ]}),
        )
        .await,
    );
    assert_eq!(refused.key(), "insufficient");
    assert_eq!(
        held(&host, "danny").await[0],
        ("ochre".to_owned(), 1),
        "nothing was taken"
    );
    let batch: Changed = done(
        post(
            &host,
            path::INVENTORY_BATCH,
            json!({"owner": "danny", "changes": [
                {"op": "add", "item": "ochre", "count": 5, "why": "bought"},
                {"op": "consume", "item": "brush", "count": 1}
            ]}),
        )
        .await,
    );
    assert_eq!(batch.applied.len(), 2);
    assert_eq!(held(&host, "danny").await[0], ("ochre".to_owned(), 6));

    let logged = lines(&host);
    assert!(logged.contains(
        &"WORLD inventory_changed owner=danny item=ochre kind=consume before=3 after=1".to_owned()
    ));
    assert!(logged.contains(
        &"WORLD inventory_changed owner=danny item=ochre kind=add before=1 after=6".to_owned()
    ));
}

#[tokio::test]
async fn every_route_refuses_with_a_typed_error() {
    let host = host().await;
    seed(&host, "danny", "character", &[("ochre", 3)]).await;
    seed(&host, "baker", "shop", &[("loaf", 1)]).await;
    let take =
        |owner: &str, item: &str, count: u64| json!({"owner": owner, "item": item, "count": count});

    let error = |reply: InventoryReply<Changed>| refusal(reply);
    assert_eq!(
        error(post(&host, path::INVENTORY_CONSUME, take("nobody", "ochre", 1)).await),
        InventoryError::UnknownOwner {
            owner: "nobody".to_owned()
        }
    );
    assert_eq!(
        error(post(&host, path::INVENTORY_CONSUME, take("Danny", "ochre", 1)).await).key(),
        "invalid_owner"
    );
    assert_eq!(
        error(post(&host, path::INVENTORY_CONSUME, take("danny", "lute", 1)).await).key(),
        "unknown_item"
    );
    assert_eq!(
        error(post(&host, path::INVENTORY_CONSUME, take("danny", "Ochre", 1)).await).key(),
        "invalid_item"
    );
    assert_eq!(
        error(post(&host, path::INVENTORY_CONSUME, take("danny", "ochre", 0)).await).key(),
        "zero_count"
    );
    assert_eq!(
        error(post(&host, path::INVENTORY_REMOVE, take("danny", "ochre", 4)).await).key(),
        "insufficient"
    );
    assert_eq!(
        error(post(&host, path::INVENTORY_ADD, take("danny", "ochre", u64::MAX),).await).key(),
        "overflow"
    );
    assert_eq!(
        error(post(&host, path::INVENTORY_ADD, take("danny", "brush", 1)).await).key(),
        "missing_words"
    );
    assert_eq!(
        error(
            post(
                &host,
                path::INVENTORY_BATCH,
                json!({"owner": "danny", "changes": []})
            )
            .await
        )
        .key(),
        "empty_batch"
    );
    assert_eq!(
        error(
            post(
                &host,
                path::INVENTORY_BATCH,
                json!({"owner": "danny", "changes": [
                    {"op": "remove", "item": "ochre", "count": 1},
                    {"op": "consume", "item": "ochre", "count": 1}
                ]}),
            )
            .await
        )
        .key(),
        "duplicate_item"
    );
    assert_eq!(
        error(
            post(
                &host,
                path::INVENTORY_SET,
                json!({"owner": "danny", "kind": "character",
                    "items": [item("a", 1), item("a", 2)]}),
            )
            .await
        )
        .key(),
        "duplicate_item"
    );
    assert_eq!(
        error(
            post(
                &host,
                path::INVENTORY_TRANSFER,
                json!({"from": "danny", "to": "danny", "item": "ochre", "count": 1}),
            )
            .await
        )
        .key(),
        "same_owner"
    );
    assert_eq!(
        error(post(&host, path::INVENTORY_REMOVE, json!({"owner": "danny"})).await).key(),
        "invalid_body"
    );
    assert_eq!(
        error(
            post(
                &host,
                path::INVENTORY_REMOVE,
                json!({"owner": "danny", "item": "ochre", "count": -1}),
            )
            .await
        )
        .key(),
        "invalid_body",
        "a count is never negative"
    );
    assert_eq!(
        error(
            post(
                &host,
                path::INVENTORY_REMOVE,
                json!({"owner": "danny", "item": "ochre", "count": 1, "name": "x"}),
            )
            .await
        )
        .key(),
        "invalid_body",
        "words are for add alone"
    );
    assert_eq!(
        refusal(read::<InventoryView>(&host, path::INVENTORY_OWNER).await).key(),
        "invalid_query"
    );
    assert_eq!(
        refusal(owner_view(&host, "nobody").await).key(),
        "unknown_owner"
    );
    assert_eq!(
        refusal(owner_view(&host, "Danny").await).key(),
        "invalid_owner"
    );
    assert_eq!(
        refusal(read::<History>(&host, &format!("{}?owner=Danny", path::INVENTORY_HISTORY)).await)
            .key(),
        "invalid_owner"
    );
    assert_eq!(
        held(&host, "danny").await,
        [("ochre".to_owned(), 3)],
        "refusals changed nothing"
    );
    assert!(
        lines(&host)
            .contains(&"WORLD refused verb=inventory_consume error=unknown_owner".to_owned())
    );
}

#[tokio::test]
async fn a_transfer_across_the_routes_is_atomic() {
    let host = host().await;
    seed(&host, "danny", "character", &[("ochre", 3)]).await;
    seed(&host, "stash", "party", &[("rope", 1)]).await;
    let transfer = |from: &str, to: &str, item: &str, count: u64| {
        let why = "shared";
        json!({"from": from, "to": to, "item": item, "count": count, "why": why})
    };

    let moved: Changed = done(
        post(
            &host,
            path::INVENTORY_TRANSFER,
            transfer("danny", "stash", "ochre", 2),
        )
        .await,
    );
    assert_eq!(moved.owners.len(), 2);
    assert_eq!(moved.owners[0].inventory.owner, "danny", "the giver first");
    assert_eq!(held(&host, "danny").await, [("ochre".to_owned(), 1)]);
    assert_eq!(
        held(&host, "stash").await,
        [("rope".to_owned(), 1), ("ochre".to_owned(), 2)]
    );

    // Every refusal leaves both sides as they were.
    let before = (held(&host, "danny").await, held(&host, "stash").await);
    for (body, key) in [
        (transfer("danny", "stash", "ochre", 2), "insufficient"),
        (transfer("danny", "nobody", "ochre", 1), "unknown_owner"),
        (transfer("nobody", "stash", "ochre", 1), "unknown_owner"),
        (transfer("danny", "stash", "lute", 1), "unknown_item"),
        (transfer("danny", "stash", "ochre", 0), "zero_count"),
    ] {
        assert_eq!(
            refusal::<Changed>(post(&host, path::INVENTORY_TRANSFER, body).await).key(),
            key
        );
        assert_eq!(
            (held(&host, "danny").await, held(&host, "stash").await),
            before
        );
    }
    let logged = lines(&host);
    assert!(
        logged.contains(
            &"WORLD inventory_changed owner=danny item=ochre kind=transfer_out before=3 after=1"
                .to_owned()
        )
    );
    assert!(
        logged.contains(
            &"WORLD inventory_changed owner=stash item=ochre kind=transfer_in before=0 after=2"
                .to_owned()
        )
    );
}

#[tokio::test]
async fn the_history_is_the_hosts_change_lines_for_one_owner_or_all() {
    let host = host().await;
    seed(&host, "danny", "character", &[("ochre", 5)]).await;
    seed(&host, "baker", "shop", &[("loaf", 5)]).await;
    for count in [1, 1, 1] {
        let _: Changed = done(
            post(
                &host,
                path::INVENTORY_CONSUME,
                json!({"owner": "danny", "item": "ochre", "count": count}),
            )
            .await,
        );
    }
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_CONSUME,
            json!({"owner": "baker", "item": "loaf", "count": 2}),
        )
        .await,
    );
    let lines_of = |history: History| -> Vec<String> {
        history
            .entries
            .into_iter()
            .map(|entry| entry.line)
            .collect()
    };
    let danny =
        done(read::<History>(&host, &format!("{}?owner=danny", path::INVENTORY_HISTORY)).await);
    assert_eq!(danny.entries.len(), 4, "the set and three consumes");
    assert!(
        danny
            .entries
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence)
    );
    let newest = done(
        read::<History>(
            &host,
            &format!("{}?owner=danny&limit=2", path::INVENTORY_HISTORY),
        )
        .await,
    );
    assert_eq!(newest.entries, danny.entries[2..]);
    assert!(
        lines_of(newest)
            .iter()
            .all(|line| line.contains("owner=danny ") && line.contains("kind=consume"))
    );
    let all = done(read::<History>(&host, path::INVENTORY_HISTORY).await);
    assert_eq!(all.entries.len(), 6);
    let nobody =
        done(read::<History>(&host, &format!("{}?owner=dan", path::INVENTORY_HISTORY)).await);
    assert!(nobody.entries.is_empty(), "an owner id is matched whole");
}

#[tokio::test]
async fn any_speaking_character_has_its_own_judged_inventory() {
    use InventoryReason::{Gained, UsedUp};
    let host = host().await;
    seed(&host, "danny", "character", &[("ochre", 3)]).await;
    seed(&host, "baker", "shop", &[("loaf", 4)]).await;
    let taken = take_judged_changes(&host.state, "baker", &[delta("loaf", -1, UsedUp)], &[]);
    assert_eq!(
        (taken[0].owner.as_str(), taken[0].before, taken[0].after),
        ("baker", 4, 3)
    );
    assert_eq!(
        inventory_of(&host.state, "danny")[0].count,
        3,
        "another owner's list is not touched"
    );
    // Each delta is judged on its own: a refused one is one line, and a line with a refused entry
    // changes nothing at all.
    for refused in [
        delta("ochre", -4, UsedUp),
        delta("loaf", 1, Gained),
        delta("ochre", -1, Gained),
    ] {
        assert!(take_judged_changes(&host.state, "danny", &[refused], &[]).is_empty());
    }
    assert_eq!(inventory_of(&host.state, "danny")[0].count, 3);
    let both = take_judged_changes(
        &host.state,
        "danny",
        &[
            delta("lute", -1, UsedUp),
            delta("ochre", -1, UsedUp),
            delta("ochre", -1, UsedUp),
        ],
        &[],
    );
    assert!(both.is_empty(), "the unknown item refuses the whole line");
    assert_eq!(inventory_of(&host.state, "danny")[0].count, 3);
    let twice = take_judged_changes(
        &host.state,
        "danny",
        &[delta("ochre", -1, UsedUp), delta("ochre", -1, UsedUp)],
        &[],
    );
    assert_eq!(twice.len(), 1, "the two entries of one item are one change");
    assert_eq!(inventory_of(&host.state, "danny")[0].count, 1);
    let refused = lines(&host)
        .into_iter()
        .filter(|line| line.starts_with("WORLD refused verb=inventory_judged"))
        .collect::<Vec<_>>();
    assert_eq!(
        refused,
        [
            "WORLD refused verb=inventory_judged error=insufficient",
            "WORLD refused verb=inventory_judged error=missing_words",
            "WORLD refused verb=inventory_judged error=invalid_reason",
            "WORLD refused verb=inventory_judged error=unknown_item",
        ]
    );
    // A character with no inventory, or an empty judgement, is nothing to do.
    assert!(
        take_judged_changes(&host.state, "nobody", &[delta("ochre", -1, UsedUp)], &[]).is_empty()
    );
    assert!(take_judged_changes(&host.state, "danny", &[], &[]).is_empty());
    assert!(inventory_of(&host.state, "nobody").is_empty());
}

#[tokio::test]
async fn a_judged_line_cannot_use_up_a_kept_item_but_may_wear_it_out_and_bring_in_new_ones() {
    use InventoryReason::{Gained, UsedUp, WornOut};
    let host = host().await;
    let kept = |id: &str, count: u64| {
        let look = "as it looks";
        json!({"id": id, "name": id, "look": look, "use": "kept", "count": count})
    };
    let ochre = json!({"id": "ochre", "name": "ochre", "look": "yellow earth", "count": 3});
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_SET,
            json!({"owner": "danny", "kind": "character",
                "items": [kept("easel", 1), kept("brushes", 5), ochre]}),
        )
        .await,
    );
    // The easel and the brushes are used to paint, and the ochre is used up with them.
    let taken = take_judged_changes(
        &host.state,
        "danny",
        &[
            delta("easel", -1, UsedUp),
            delta("brushes", -1, UsedUp),
            delta("ochre", -1, UsedUp),
        ],
        &[],
    );
    assert!(
        taken.is_empty(),
        "a kept item used up refuses the whole line"
    );
    assert_eq!(
        held(&host, "danny").await,
        [
            ("easel".to_owned(), 1),
            ("brushes".to_owned(), 5),
            ("ochre".to_owned(), 3)
        ]
    );
    let ochre_only = take_judged_changes(&host.state, "danny", &[delta("ochre", -1, UsedUp)], &[]);
    assert_eq!(ochre_only.len(), 1);
    // A brush that wears out, judged so, drops by one.
    let worn = take_judged_changes(&host.state, "danny", &[delta("brushes", -1, WornOut)], &[]);
    assert_eq!((worn[0].before, worn[0].after), (5, 4));

    // Buying something new: the judge gives it an id, a name, a look and its use.
    let new = |id: &str, count: i64| InventoryDelta {
        name: Some("Blue lapis".to_owned()),
        look: Some("deep blue stone, ground fine".to_owned()),
        usage: Some(ItemUse::Consumed),
        source: Some(GainSource::Given),
        giver: Some("baker".to_owned()),
        ..delta(id, count, Gained)
    };
    let baker = ["baker".to_owned()];
    let bought = take_judged_changes(&host.state, "danny", &[new("lapis", 2)], &baker);
    assert_eq!(
        (bought[0].kind, bought[0].before, bought[0].after),
        (ChangeKind::Add, 0, 2)
    );
    let stored = done(owner_view(&host, "danny").await).inventory;
    let lapis = stored.item("lapis").unwrap();
    assert_eq!(
        (lapis.name.as_str(), lapis.usage),
        ("Blue lapis", ItemUse::Consumed)
    );
    // Without its words, or with an id that is not one, it is refused.
    for refused in [delta("saffron", 1, Gained), new("Saffron Gold", 1)] {
        assert!(take_judged_changes(&host.state, "danny", &[refused], &baker).is_empty());
    }
    assert!(stored.item("saffron").is_none());
    let errors: Vec<_> = lines(&host)
        .into_iter()
        .filter(|line| line.starts_with("WORLD refused verb=inventory_judged"))
        .collect();
    assert_eq!(
        errors,
        [
            "WORLD refused verb=inventory_judged error=unreasoned_loss",
            "WORLD refused verb=inventory_judged error=unreasoned_loss",
            "WORLD refused verb=inventory_judged error=missing_words",
            "WORLD refused verb=inventory_judged error=invalid_item",
        ]
    );
    // No count of a new item is too large: only zero and overflow are refused.
    let sack = take_judged_changes(&host.state, "danny", &[new("pigment_sack", 50_000)], &baker);
    assert_eq!(sack[0].after, 50_000);
    // The same refusal on the explicit route, and a kept item added by the route keeps its use.
    assert_eq!(
        refusal::<Changed>(
            post(
                &host,
                path::INVENTORY_CONSUME,
                json!({"owner": "danny", "item": "easel", "count": 1}),
            )
            .await
        )
        .key(),
        "kept_item"
    );
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_ADD,
            json!({"owner": "danny", "item": "satchel", "count": 1, "name": "satchel",
                "look": "worn leather", "use": "kept"}),
        )
        .await,
    );
    assert_eq!(
        done(owner_view(&host, "danny").await)
            .inventory
            .item("satchel")
            .map(|satchel| satchel.usage),
        Some(ItemUse::Kept)
    );
    assert_eq!(
        refusal::<Changed>(
            post(
                &host,
                path::INVENTORY_ADD,
                json!({"owner": "danny", "item": "twine", "count": 1, "name": "twine",
                    "look": "coarse", "use": "forever"}),
            )
            .await
        )
        .key(),
        "invalid_body"
    );
}

#[tokio::test]
async fn the_stored_shape_is_a_document_for_each_owner_and_an_index_and_never_a_file() {
    let host = host().await;
    seed(&host, "danny", "character", &[("ochre", 3)]).await;
    seed(&host, "baker", "shop", &[("loaf", 4)]).await;
    let world = host.state.world_book().snapshot();
    let stored = serde_json::to_value(&world.inventories["danny"]).unwrap();
    assert_eq!(
        stored,
        json!({
            "schema": 1, "owner": "danny", "kind": "character",
            "items": [{"id": "ochre", "name": "ochre", "look": "the ochre as it looks",
                "use": "consumed", "count": 3}]
        })
    );
    let list = done(read::<OwnerList>(&host, path::INVENTORY).await);
    assert_eq!(
        serde_json::to_value(&list).unwrap(),
        json!({"owners": [
            {"owner": "baker", "kind": "shop", "items": 1, "units": 4},
            {"owner": "danny", "kind": "character", "items": 1, "units": 3}
        ]})
    );
    assert!(
        !host.playground_path("assets/world/inventory").exists(),
        "an inventory is kept in the campaign's world, never as a file"
    );
}

#[tokio::test]
async fn many_owners_behave_as_one_does() {
    let host = host().await;
    const OWNERS: usize = 60;
    for number in 0..OWNERS {
        let kind = if number % 10 == 0 {
            "shop"
        } else {
            "character"
        };
        seed(
            &host,
            &format!("npc-{number:02}"),
            kind,
            &[("coin", 10), ("rags", 1)],
        )
        .await;
    }
    let list = done(read::<OwnerList>(&host, path::INVENTORY).await);
    assert_eq!(list.owners.len(), OWNERS);
    assert!(
        list.owners
            .windows(2)
            .all(|pair| pair[0].owner < pair[1].owner)
    );
    assert_eq!(
        host.state.world_book().snapshot().inventories.len(),
        OWNERS,
        "one document for each owner"
    );

    // A change to one owner changes that owner's document and the index, and no other owner's.
    let untouched = host.state.world_book().snapshot().inventories["npc-07"].clone();
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_CONSUME,
            json!({"owner": "npc-03", "item": "coin", "count": 4}),
        )
        .await,
    );
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_TRANSFER,
            json!({"from": "npc-03", "to": "npc-10", "item": "coin", "count": 6}),
        )
        .await,
    );
    assert_eq!(
        host.state.world_book().snapshot().inventories["npc-07"],
        untouched
    );
    assert_eq!(held(&host, "npc-03").await[0], ("coin".to_owned(), 0));
    assert_eq!(held(&host, "npc-10").await[0], ("coin".to_owned(), 16));
    let list = done(read::<OwnerList>(&host, path::INVENTORY).await);
    let units = |owner: &str| {
        list.owners
            .iter()
            .find(|row| row.owner == owner)
            .map(|row| row.units)
    };
    assert_eq!(units("npc-03"), Some(1));
    assert_eq!(units("npc-10"), Some(17));
    assert_eq!(list.owners.len(), OWNERS);

    // Every owner is judged on its own list: each of them spends one coin at once.
    let spend = delta("coin", -1, InventoryReason::UsedUp);
    let handles: Vec<_> = (0..OWNERS)
        .filter(|number| *number != 3)
        .map(|number| {
            let state = std::sync::Arc::clone(&host.state);
            let spend = spend.clone();
            std::thread::spawn(move || {
                take_judged_changes(&state, &format!("npc-{number:02}"), &[spend], &[]).len()
            })
        })
        .collect();
    let taken: usize = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .sum();
    assert_eq!(taken, OWNERS - 1);
    assert_eq!(held(&host, "npc-59").await[0], ("coin".to_owned(), 9));
    assert_eq!(held(&host, "npc-10").await[0], ("coin".to_owned(), 15));
}

#[test]
fn the_verbs_read_their_words() {
    let parse = |line: &str| parse_inventory(&split_words(line).unwrap());
    assert_eq!(parse("").unwrap(), InventoryCommand::List);
    assert_eq!(parse("list").unwrap(), InventoryCommand::List);
    assert_eq!(
        parse("get danny").unwrap(),
        InventoryCommand::Get {
            owner: "danny".to_owned()
        }
    );
    assert!(matches!(
        parse("set danny character items.json").unwrap(),
        InventoryCommand::Set {
            kind: OwnerKind::Character,
            ..
        }
    ));
    assert!(matches!(
        parse("set danny bank items.json"),
        Err(CommandError::BadChoice { .. })
    ));
    let InventoryCommand::Add(add) =
        parse(r#"add danny brush 2 name="a brush" look="splayed bristles" why=bought"#).unwrap()
    else {
        panic!("an add");
    };
    assert_eq!(
        (
            add.count,
            add.name.as_deref(),
            add.look.as_deref(),
            add.why.as_str()
        ),
        (2, Some("a brush"), Some("splayed bristles"), "bought")
    );
    assert!(matches!(
        parse("consume danny ochre 1 why=sky").unwrap(),
        InventoryCommand::Consume(_)
    ));
    assert!(matches!(
        parse("remove danny ochre 1").unwrap(),
        InventoryCommand::Remove(_)
    ));
    assert!(matches!(
        parse("transfer danny stash ochre 2 why=shared").unwrap(),
        InventoryCommand::Transfer(_)
    ));
    assert!(matches!(
        parse("batch danny changes.json").unwrap(),
        InventoryCommand::Batch { .. }
    ));
    let InventoryCommand::Pay(pay) = parse(r#"pay hero-1 ferryman 50 why="ferry fare""#).unwrap()
    else {
        panic!("a pay");
    };
    assert_eq!(
        (
            pay.from.as_str(),
            pay.to.as_str(),
            pay.amount_cp,
            pay.why.as_str()
        ),
        ("hero-1", "ferryman", 50, "ferry fare")
    );
    assert!(matches!(
        parse("pay hero-1 ferryman five"),
        Err(CommandError::BadChoice { .. })
    ));
    assert_eq!(
        parse("history danny limit=5").unwrap(),
        InventoryCommand::History {
            owner: Some("danny".to_owned()),
            limit: Some(5)
        }
    );
    assert_eq!(
        parse("history").unwrap(),
        InventoryCommand::History {
            owner: None,
            limit: None
        }
    );
    assert!(matches!(
        parse("sheets danny").unwrap(),
        InventoryCommand::Sheets { .. }
    ));
    for bad in [
        "consume danny ochre",
        "consume danny ochre many",
        "consume danny ochre 1 name=x",
        "consume danny ochre 1 why=a why=b",
        "transfer danny stash ochre",
        "help",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn every_error_has_its_own_key_a_sentence_and_a_status() {
    use crate::dev_http::BodyError;
    let errors = [
        InventoryError::InvalidQuery(crate::dev_http::QueryError {
            detail: "x".to_owned(),
        }),
        InventoryError::InvalidOwner {
            owner: "X".to_owned(),
        },
        InventoryError::InvalidItem {
            item: "X".to_owned(),
        },
        InventoryError::InvalidSchema { schema: 2 },
        InventoryError::UnknownOwner {
            owner: "x".to_owned(),
        },
        InventoryError::UnknownItem {
            owner: "x".to_owned(),
            item: "y".to_owned(),
        },
        InventoryError::DuplicateItem {
            item: "y".to_owned(),
        },
        InventoryError::MissingWords {
            item: "y".to_owned(),
        },
        InventoryError::EmptyBatch,
        InventoryError::ZeroCount {
            item: "y".to_owned(),
        },
        InventoryError::Insufficient {
            owner: "x".to_owned(),
            item: "y".to_owned(),
            have: 1,
            asked: 2,
        },
        InventoryError::InvalidReason {
            item: "y".to_owned(),
        },
        InventoryError::UnsourcedGain {
            item: "y".to_owned(),
        },
        InventoryError::UnreasonedLoss {
            item: "y".to_owned(),
        },
        InventoryError::KeptItem {
            owner: "x".to_owned(),
            item: "y".to_owned(),
        },
        InventoryError::Overflow {
            owner: "x".to_owned(),
            item: "y".to_owned(),
        },
        InventoryError::SameOwner {
            owner: "x".to_owned(),
        },
        InventoryError::NotSaved {
            cause: crate::world::book::WorldCommitError::NotCommitted,
        },
        InventoryError::InvalidOperation,
        InventoryError::OperationRequired,
        InventoryError::OperationReused,
        InventoryError::Stopped,
    ];
    let mut keys: Vec<&str> = errors.iter().map(InventoryError::key).collect();
    keys.push(
        InventoryError::InvalidBody(BodyError::from_json(
            &serde_json::from_str::<u8>("x").unwrap_err(),
        ))
        .key(),
    );
    let distinct = keys.len();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), distinct, "no two errors share a key");
    for error in &errors {
        assert!(!error.to_string().is_empty());
        assert_eq!(
            json!(error)["error"],
            error.key(),
            "the key is the serde tag"
        );
        let _ = error.status();
    }
}

fn gain(item: &str, count: i64, source: Option<GainSource>) -> InventoryDelta {
    InventoryDelta {
        name: Some(item.to_owned()),
        look: Some(format!("{item} up close")),
        usage: Some(ItemUse::Consumed),
        source,
        ..delta(item, count, InventoryReason::Gained)
    }
}

fn counted(items: &[(&str, u64)]) -> Vec<ItemCount> {
    items
        .iter()
        .map(|(item, count)| ItemCount {
            item: (*item).to_owned(),
            count: *count,
        })
        .collect()
}

/// A gain by exchange, paying with `paid`.
fn bought(item: &str, count: i64, paid: &[(&str, u64)]) -> InventoryDelta {
    InventoryDelta {
        paid_with: counted(paid),
        ..gain(item, count, Some(GainSource::Exchange))
    }
}

fn spent(item: &str, count: i64) -> InventoryDelta {
    delta(item, -count, InventoryReason::UsedUp)
}

fn purse() -> Inventory {
    inventory(
        "danny",
        OwnerKind::Character,
        &[
            ("coins", 14),
            ("ochre", 3),
            ("boards", 4),
            ("painting", 1),
            ("charcoal", 6),
        ],
    )
    .with_kept("painting")
}

fn judged(deltas: &[InventoryDelta], things: &[&str], present: &[&str]) -> Judged {
    let things: Vec<String> = things.iter().map(|thing| (*thing).to_owned()).collect();
    let present: Vec<String> = present.iter().map(|who| (*who).to_owned()).collect();
    judge_deltas(
        &purse(),
        deltas,
        &GainContext {
            things: &things,
            lying: &[],
            searched: &[],
            known: &[],
            present: &present,
        },
    )
}

fn unsourced(item: &str) -> InventoryError {
    InventoryError::UnsourcedGain {
        item: item.to_owned(),
    }
}

#[test]
fn a_gain_with_no_source_is_refused_goods_do_not_appear_from_nowhere() {
    // Held or new, with words or without, a gain that names no source is refused.
    let out = judged(&[gain("ochre", 2, None), gain("boards", 1, None)], &[], &[]);
    assert!(out.changes.is_empty());
    assert_eq!(out.refused, [unsourced("ochre"), unsourced("boards")]);
    // The live case: goods taken at a road, one coin down, nothing offered gone.
    let road = judged(
        &[
            spent("coins", 1),
            bought("boards", 1, &[("painting", 1)]),
            bought("ochre", 1, &[("painting", 1)]),
        ],
        &[],
        &[],
    );
    assert!(
        road.changes
            .iter()
            .all(|change| matches!(change, InventoryChange::Consume { .. })),
        "no gain stands without the painting going down: {:?}",
        road.changes
    );
    assert_eq!(road.refused, [unsourced("boards"), unsourced("ochre")]);
}

#[test]
fn an_exchange_with_the_payment_in_the_same_batch_applies_both_sides() {
    let out = judged(
        &[spent("coins", 2), bought("ochre", 2, &[("coins", 2)])],
        &[],
        &[],
    );
    assert!(out.refused.is_empty());
    assert_eq!(out.changes.len(), 2);
    let (after, applied) = apply_changes(&purse(), &out.changes).unwrap();
    assert_eq!(counts(&after)[..2], [("coins", 12), ("ochre", 5)]);
    assert_eq!(applied.len(), 2);
    // Selling a thing is that thing going down for the coin.
    let sold = judged(
        &[
            delta("painting", -1, InventoryReason::Sold),
            bought("coins", 3, &[("painting", 1)]),
        ],
        &[],
        &[],
    );
    assert!(sold.refused.is_empty());
    assert_eq!(sold.changes.len(), 2);
    let (after, _) = apply_changes(&purse(), &sold.changes).unwrap();
    assert_eq!(
        after.item("painting").map(|painting| painting.count),
        Some(0)
    );
    assert_eq!(after.item("coins").map(|coins| coins.count), Some(17));
}

#[test]
fn an_exchange_whose_payment_is_missing_or_short_is_refused_with_its_payment() {
    // No payment in the batch at all.
    let none = judged(&[bought("ochre", 2, &[("coins", 2)])], &[], &[]);
    assert!(none.changes.is_empty());
    assert_eq!(none.refused, [unsourced("ochre")]);
    // A payment short of what the gain names: the gain is refused, and the coin that was to pay for
    // it does not go down either, so neither side applies.
    let short = judged(
        &[spent("coins", 1), bought("ochre", 2, &[("coins", 2)])],
        &[],
        &[],
    );
    assert!(short.changes.is_empty(), "{:?}", short.changes);
    assert_eq!(short.refused, [unsourced("ochre")]);
    // A payment that cannot be made (more coins than held) refuses the payment and the gain.
    let broke = judged(
        &[spent("coins", 99), bought("ochre", 2, &[("coins", 99)])],
        &[],
        &[],
    );
    assert!(broke.changes.is_empty());
    assert_eq!(
        broke
            .refused
            .iter()
            .map(InventoryError::key)
            .collect::<Vec<_>>(),
        ["insufficient", "unsourced_gain"]
    );
    // An exchange that names nothing paid, or a count of zero, has no source.
    let nothing = judged(&[bought("ochre", 1, &[])], &[], &[]);
    let zero = judged(
        &[spent("coins", 1), bought("ochre", 1, &[("coins", 0)])],
        &[],
        &[],
    );
    assert_eq!(nothing.refused, [unsourced("ochre")]);
    assert_eq!(zero.refused, [unsourced("ochre")]);
    // A coin pays for one gain only: the second claim on the same coin is refused.
    let twice = judged(
        &[
            spent("coins", 1),
            bought("ochre", 1, &[("coins", 1)]),
            bought("boards", 1, &[("coins", 1)]),
        ],
        &[],
        &[],
    );
    assert!(
        twice.changes.is_empty(),
        "a deal applies whole or not at all"
    );
    assert_eq!(twice.refused, [unsourced("boards")]);
}

#[test]
fn a_found_gain_needs_a_thing_offered_here() {
    let found = |thing: Option<&str>| InventoryDelta {
        place_thing: thing.map(str::to_owned),
        ..gain("rope", 1, Some(GainSource::Found))
    };
    let standing = judged(&[found(Some("well"))], &["well", "gate"], &[]);
    assert!(standing.refused.is_empty());
    for (thing, offered) in [
        (Some("cart"), vec!["well"]),
        (Some("well"), vec![]),
        (None, vec!["well"]),
    ] {
        let out = judged(&[found(thing)], &offered, &[]);
        assert!(out.changes.is_empty());
        assert_eq!(out.refused, [unsourced("rope")]);
    }
}

#[test]
fn a_search_finds_one_thing_at_a_thing_and_never_money() {
    let found = |item: &str, count: i64| InventoryDelta {
        place_thing: Some("well".to_owned()),
        ..gain(item, count, Some(GainSource::Found))
    };
    // "I search the well and find 1000 gold": a coin is no thing of the place and no catalog item.
    let unknown_gold = [InventoryError::UnknownItem {
        owner: "danny".to_owned(),
        item: "gold-piece".to_owned(),
    }];
    let gold = judged(&[found("gold-piece", 1000)], &["well"], &[]);
    assert!(gold.changes.is_empty());
    assert_eq!(gold.refused, unknown_gold);
    assert_eq!(
        judged(&[found("gold-piece", 1)], &["well"], &[]).refused,
        unknown_gold
    );
    // The thing says no count of what is there: a search finds one thing, not a heap.
    assert_eq!(
        judged(&[found("rope", 3)], &["well"], &[]).refused,
        [unsourced("rope")]
    );
    let two = judged(&[found("rope", 1), found("bucket", 1)], &["well"], &[]);
    assert!(two.changes.is_empty());
    assert_eq!(two.refused, [unsourced("bucket")]);
    assert!(
        judged(&[found("rope", 1)], &["well"], &[])
            .refused
            .is_empty()
    );
}

#[test]
fn a_find_is_a_trinket_that_exists_never_an_id_made_up_for_it() {
    let found = |item: &str| InventoryDelta {
        place_thing: Some("gate".to_owned()),
        ..gain(item, 1, Some(GainSource::Found))
    };
    let unknown = |item: &str| InventoryError::UnknownItem {
        owner: "danny".to_owned(),
        item: item.to_owned(),
    };
    // Host 38: "this time I find a handful of gold coins" judged as a found `gold-coins`.
    for invented in ["gold-coins", "silver_coins", "treasure"] {
        let out = judged(&[found(invented)], &["gate"], &[]);
        assert!(out.changes.is_empty(), "{invented}");
        assert_eq!(out.refused, [unknown(invented)]);
    }
    // A thing of the place is never taken (nothing records it portable), and a catalog item worth
    // more than a trinket is no find: plate armour (1,500 gp) is not lying at a gate.
    for not_found in ["gate", "plate-armor"] {
        let out = judged(&[found(not_found)], &["gate"], &[]);
        assert_eq!(out.refused, [unknown(not_found)], "{not_found}");
    }
    // A catalog trinket (rope, 1 gp; a torch, 1 cp) stands.
    for trinket in ["rope", "torch"] {
        let out = judged(&[found(trinket)], &["gate"], &[]);
        assert!(out.refused.is_empty(), "{trinket}: {:?}", out.refused);
    }
    // An item the world file knows may be found when it is a trinket too.
    let things = vec!["gate".to_owned()];
    let known = vec![("moon-pearl".to_owned(), 50), ("crown".to_owned(), 50_000)];
    let with_known = |item: &str, searched: &[String]| {
        judge_deltas(
            &purse(),
            &[found(item)],
            &GainContext {
                things: &things,
                lying: &[],
                searched,
                known: &known,
                present: &[],
            },
        )
    };
    assert!(with_known("moon-pearl", &[]).refused.is_empty());
    assert_eq!(with_known("crown", &[]).refused, [unknown("crown")]);
    // A thing searched to a find already yields nothing more.
    assert_eq!(
        with_known("moon-pearl", &things).refused,
        [unsourced("moon-pearl")]
    );
}

#[test]
fn something_worthless_is_gathered_from_the_place_itself_never_money_or_goods_of_value() {
    let gathered = |item: &str, count: i64| gain(item, count, Some(GainSource::Gathered));
    // Host 45: "I gather a few dry sticks from the hedgerow", the hedgerow no thing of the place.
    let sticks = judged(&[gathered("dry-sticks", 4)], &["handcart"], &[]);
    assert!(sticks.refused.is_empty(), "{:?}", sticks.refused);
    assert_eq!(sticks.changes.len(), 1);
    // A catalog item worth a copper apiece may be gathered, a little of it.
    assert!(judged(&[gathered("torch", 5)], &[], &[]).refused.is_empty());
    // Never coins, goods of value, or a thing of the place named (that is a find).
    for (item, count) in [
        ("gold-piece", 1),
        ("rope", 1),
        ("plate-armor", 1),
        ("torch", 101),
    ] {
        assert_eq!(
            judged(&[gathered(item, count)], &[], &[]).refused,
            [unsourced(item)],
            "{item}*{count}"
        );
    }
    let named = InventoryDelta {
        place_thing: Some("handcart".to_owned()),
        ..gathered("dry-sticks", 1)
    };
    assert_eq!(
        judged(&[named], &["handcart"], &[]).refused,
        [unsourced("dry-sticks")]
    );
}

#[test]
fn a_given_gain_needs_another_character_present() {
    let given = |from: Option<&str>| InventoryDelta {
        giver: from.map(str::to_owned),
        ..gain("loaf", 1, Some(GainSource::Given))
    };
    let standing = judged(&[given(Some("baker"))], &[], &["baker", "danny"]);
    assert!(standing.refused.is_empty());
    for from in [Some("nobody"), Some("danny"), None] {
        let out = judged(&[given(from)], &[], &["baker", "danny"]);
        assert!(out.changes.is_empty());
        assert_eq!(out.refused, [unsourced("loaf")]);
    }
}

#[test]
fn a_made_gain_needs_its_inputs_used_up_in_the_same_batch() {
    let made = |inputs: &[(&str, u64)]| InventoryDelta {
        made_from: counted(inputs),
        ..gain("study", 1, Some(GainSource::Made))
    };
    let ok = judged(
        &[
            spent("boards", 1),
            spent("ochre", 1),
            made(&[("boards", 1), ("ochre", 1)]),
        ],
        &[],
        &[],
    );
    assert!(ok.refused.is_empty());
    let (after, _) = apply_changes(&purse(), &ok.changes).unwrap();
    assert_eq!(after.item("study").map(|study| study.count), Some(1));
    assert_eq!(after.item("boards").map(|boards| boards.count), Some(3));
    // An input that is not used up refuses the gain and the input that was.
    let missing = judged(
        &[spent("boards", 1), made(&[("boards", 1), ("ochre", 1)])],
        &[],
        &[],
    );
    assert!(missing.changes.is_empty());
    assert_eq!(missing.refused, [unsourced("study")]);
}

#[tokio::test]
async fn a_dagger_thrown_lies_at_the_place_and_is_picked_back_up_there_only() {
    use crate::world::request::{PlaceSet, WorldReply};
    use crate::world::routes::path as world_path;
    let host = host().await;
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_SET,
            json!({"owner": "hero-11", "kind": "character", "items": [
                {"id": "dagger", "name": "Dagger", "look": "a plain dagger", "use": "kept",
                 "count": 2, "price_cp": 200}
            ]}),
        )
        .await,
    );
    let arrive = |id: &str| {
        json!({"place": {"id": id, "name": "a field",
            "things": [{"id": "old-oak", "name": "the old oak", "look": "a broad oak"}]}})
    };
    let _: WorldReply<PlaceSet> =
        post_json(host.port, world_path::WORLD_ARRIVE, &arrive("field-1"))
            .await
            .unwrap();
    // Host 42: "I throw one of my daggers at the nearest tree".
    let thrown = InventoryDelta {
        reason: Some(InventoryReason::Left),
        what_happened: Some("thrown at the oak".to_owned()),
        ..delta("dagger", -1, InventoryReason::Left)
    };
    assert_eq!(
        take_judged_changes(&host.state, "hero-11", &[thrown], &[]).len(),
        2
    );
    assert_eq!(held(&host, "hero-11").await, [("dagger".to_owned(), 1)]);
    assert_eq!(
        super::inventory::lying_here(&host.state),
        [ItemCount {
            item: "dagger".to_owned(),
            count: 1
        }]
    );
    let log: Vec<String> = host
        .state
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|line| line.text)
        .collect();
    assert!(log.contains(&"INVENTORY left owner=hero-11 item=dagger qty=1 at=field-1".to_owned()));
    // "I go and pick my dagger back up": a find of the lying dagger itself, worth more than any
    // trinket, since it is the hero's own.
    let picked = InventoryDelta {
        place_thing: Some("dagger".to_owned()),
        ..gain("dagger", 1, Some(GainSource::Found))
    };
    // Elsewhere it is not there to be found.
    let _: WorldReply<PlaceSet> =
        post_json(host.port, world_path::WORLD_ARRIVE, &arrive("field-2"))
            .await
            .unwrap();
    assert!(
        take_judged_changes(&host.state, "hero-11", std::slice::from_ref(&picked), &[]).is_empty()
    );
    let _: WorldReply<PlaceSet> =
        post_json(host.port, world_path::WORLD_ARRIVE, &arrive("field-1"))
            .await
            .unwrap();
    assert_eq!(
        take_judged_changes(&host.state, "hero-11", std::slice::from_ref(&picked), &[]).len(),
        2
    );
    assert_eq!(held(&host, "hero-11").await, [("dagger".to_owned(), 2)]);
    assert!(super::inventory::lying_here(&host.state).is_empty());
    // Gone from the place: it cannot be picked up twice.
    assert!(take_judged_changes(&host.state, "hero-11", &[picked], &[]).is_empty());
}

#[tokio::test]
async fn a_judged_exchange_is_both_sides_or_neither_through_the_host() {
    use crate::world::request::{PlaceSet, WorldReply};
    use crate::world::routes::path as world_path;
    let host = host().await;
    seed(&host, "danny", "character", &[("coins", 14), ("ochre", 3)]).await;
    // Both sides.
    let paid = take_judged_changes(
        &host.state,
        "danny",
        &[spent("coins", 2), bought("ochre", 2, &[("coins", 2)])],
        &[],
    );
    assert_eq!(paid.len(), 2);
    assert_eq!(
        held(&host, "danny").await,
        [("coins".to_owned(), 12), ("ochre".to_owned(), 5)]
    );
    // Neither: the gain has no payment and the coin line is tied to it.
    let none = take_judged_changes(
        &host.state,
        "danny",
        &[spent("coins", 1), bought("ochre", 2, &[("coins", 2)])],
        &[],
    );
    assert!(none.is_empty());
    assert_eq!(
        held(&host, "danny").await,
        [("coins".to_owned(), 12), ("ochre".to_owned(), 5)]
    );
    // A found gain is checked against the things of the active place.
    let find = |thing: &str| InventoryDelta {
        place_thing: Some(thing.to_owned()),
        ..gain("rope", 1, Some(GainSource::Found))
    };
    assert!(take_judged_changes(&host.state, "danny", &[find("well")], &[]).is_empty());
    let _: WorldReply<PlaceSet> = post_json(
        host.port,
        world_path::WORLD_ARRIVE,
        &json!({"place": {"id": "roam-01", "name": "a lane",
            "things": [{"id": "well", "name": "the old well", "look": "mossy stones"}]}}),
    )
    .await
    .unwrap();
    assert!(take_judged_changes(&host.state, "danny", &[find("cart")], &[]).is_empty());
    assert_eq!(
        take_judged_changes(&host.state, "danny", &[find("well")], &[]).len(),
        1
    );
    assert_eq!(
        host.state
            .log()
            .after_sequence(0, usize::MAX)
            .into_iter()
            .filter(|line| line.text.starts_with("INVENTORY found"))
            .map(|line| line.text)
            .collect::<Vec<_>>(),
        ["INVENTORY found owner=danny item=rope from_thing=well"]
    );
    // The well was searched to a find: searched again, it yields nothing.
    assert!(take_judged_changes(&host.state, "danny", &[find("well")], &[]).is_empty());
    // Something gathered from the place itself is logged from no thing, and can be gathered again.
    let sticks = InventoryDelta {
        name: Some("dry sticks".to_owned()),
        ..gain("dry-sticks", 3, Some(GainSource::Gathered))
    };
    for _ in 0..2 {
        assert_eq!(
            take_judged_changes(&host.state, "danny", std::slice::from_ref(&sticks), &[]).len(),
            1
        );
    }
    assert!(
        host.state
            .log()
            .after_sequence(0, usize::MAX)
            .into_iter()
            .any(|line| line.text == "INVENTORY found owner=danny item=dry-sticks from_thing=-")
    );
    let refused: Vec<_> = lines(&host)
        .into_iter()
        .filter(|line| line.starts_with("WORLD refused verb=inventory_judged"))
        .collect();
    assert_eq!(
        refused,
        [
            "WORLD refused verb=inventory_judged error=unsourced_gain",
            "WORLD refused verb=inventory_judged error=unsourced_gain",
            "WORLD refused verb=inventory_judged error=unsourced_gain",
            "WORLD refused verb=inventory_judged error=unsourced_gain",
        ]
    );
}

/// A trait for the tests' one-line way to say an item of an inventory is kept.
trait WithKept {
    fn with_kept(self, item: &str) -> Self;
}

impl WithKept for Inventory {
    fn with_kept(mut self, item: &str) -> Self {
        if let Some(held) = self.items.iter_mut().find(|held| held.id == item) {
            held.usage = ItemUse::Kept;
        }
        self
    }
}

fn losing(item: &str, reason: Option<InventoryReason>) -> InventoryDelta {
    InventoryDelta {
        reason,
        what_happened: None,
        ..delta(item, -1, InventoryReason::Lost)
    }
}

fn unreasoned(item: &str) -> InventoryError {
    InventoryError::UnreasonedLoss {
        item: item.to_owned(),
    }
}

#[test]
fn a_kept_item_that_vanishes_with_no_reason_is_refused() {
    use InventoryReason::{Broken, GivenAway, Lost, Sold, UsedUp, WornOut};
    // No reason, a reason that does not fit a kept item, or a reason without what it needs.
    for vanishing in [
        losing("painting", None),
        losing("painting", Some(UsedUp)),
        losing("painting", Some(Lost)),
        InventoryDelta {
            what_happened: Some("   ".to_owned()),
            ..losing("painting", Some(Broken))
        },
        losing("painting", Some(WornOut)),
        losing("painting", Some(GivenAway)),
        InventoryDelta {
            to: Some("stranger".to_owned()),
            ..losing("painting", Some(GivenAway))
        },
        InventoryDelta {
            to: Some("danny".to_owned()),
            ..losing("painting", Some(GivenAway))
        },
        losing("painting", Some(Sold)),
    ] {
        let out = judged(std::slice::from_ref(&vanishing), &[], &["baker", "danny"]);
        assert!(out.changes.is_empty(), "{vanishing:?}");
        assert_eq!(out.refused, [unreasoned("painting")], "{vanishing:?}");
    }
    // A consumed item still needs a reason: used up, or sold with its payment.
    let out = judged(&[losing("ochre", None)], &[], &[]);
    assert_eq!(out.refused, [unreasoned("ochre")]);
}

#[test]
fn a_loss_with_a_reason_that_fits_applies() {
    use InventoryReason::{Broken, GivenAway, Lost, UsedUp, WornOut};
    let said = |what: &str| Some(what.to_owned());
    for (loss, item) in [
        (
            InventoryDelta {
                what_happened: said("it fell in the river"),
                ..losing("painting", Some(Lost))
            },
            "painting",
        ),
        (
            InventoryDelta {
                what_happened: said("the board cracked in the cold"),
                ..losing("boards", Some(Broken))
            },
            "boards",
        ),
        (
            InventoryDelta {
                what_happened: said("worn bald with use"),
                ..losing("painting", Some(WornOut))
            },
            "painting",
        ),
        (
            InventoryDelta {
                to: said("baker"),
                ..losing("painting", Some(GivenAway))
            },
            "painting",
        ),
        (losing("ochre", Some(UsedUp)), "ochre"),
    ] {
        let out = judged(std::slice::from_ref(&loss), &[], &["baker", "danny"]);
        assert!(out.refused.is_empty(), "{loss:?} {:?}", out.refused);
        assert_eq!(out.changes.len(), 1);
        let (after, applied) = apply_changes(&purse(), &out.changes).unwrap();
        assert_eq!(applied[0].before - applied[0].after, 1);
        assert_eq!(
            after.item(item).map(|held| held.count),
            purse().item(item).map(|held| held.count - 1)
        );
    }
}

#[test]
fn a_sale_goes_down_only_with_its_payment_in_the_same_batch() {
    use InventoryReason::Sold;
    // The sale and its payment apply together.
    let both = judged(
        &[
            losing("painting", Some(Sold)),
            bought("coins", 3, &[("painting", 1)]),
        ],
        &[],
        &[],
    );
    assert!(both.refused.is_empty());
    assert_eq!(both.changes.len(), 2);
    let (after, _) = apply_changes(&purse(), &both.changes).unwrap();
    assert_eq!(after.item("painting").map(|held| held.count), Some(0));
    assert_eq!(after.item("coins").map(|held| held.count), Some(17));
    // A payment that names another item, or fewer than are sold, does not pay for the sale, and the
    // gain that leaned on the sale goes with it: neither side applies.
    for payment in [
        bought("coins", 3, &[("ochre", 1)]),
        bought("coins", 3, &[("painting", 0)]),
    ] {
        let out = judged(&[losing("painting", Some(Sold)), payment], &[], &[]);
        assert!(out.changes.is_empty(), "{:?}", out.changes);
        assert_eq!(out.refused.len(), 2);
    }
    let two = InventoryDelta {
        change: -2,
        ..losing("boards", Some(Sold))
    };
    let short = judged(&[two, bought("coins", 3, &[("boards", 1)])], &[], &[]);
    assert!(short.changes.is_empty());
    // A sale whose payment is refused leaves the item where it was.
    let unpaid = judged(
        &[
            losing("painting", Some(Sold)),
            InventoryDelta {
                source: None,
                ..bought("coins", 3, &[("painting", 1)])
            },
        ],
        &[],
        &[],
    );
    assert!(unpaid.changes.is_empty());
}

#[tokio::test]
async fn a_vanishing_painting_changes_nothing_through_the_host_and_is_logged() {
    use InventoryReason::{Lost, Sold};
    let host = host().await;
    let painting = json!({"id": "painting", "name": "painting", "look": "a small study",
        "use": "kept", "count": 1});
    let coins = json!({"id": "coins", "name": "coins", "look": "silver", "count": 5});
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_SET,
            json!({"owner": "danny", "kind": "character", "items": [painting, coins]}),
        )
        .await,
    );
    assert!(
        take_judged_changes(
            &host.state,
            "danny",
            &[losing("painting", None), losing("painting", Some(Lost))],
            &[],
        )
        .is_empty()
    );
    assert_eq!(held(&host, "danny").await[0], ("painting".to_owned(), 1));
    // Sold with its payment: both sides, atomically.
    let sold = take_judged_changes(
        &host.state,
        "danny",
        &[
            losing("painting", Some(Sold)),
            bought("coins", 4, &[("painting", 1)]),
        ],
        &[],
    );
    assert_eq!(sold.len(), 2);
    assert_eq!(
        held(&host, "danny").await,
        [("painting".to_owned(), 0), ("coins".to_owned(), 9)]
    );
    let refused: Vec<_> = lines(&host)
        .into_iter()
        .filter(|line| line.starts_with("WORLD refused verb=inventory_judged"))
        .collect();
    assert_eq!(
        refused,
        [
            "WORLD refused verb=inventory_judged error=unreasoned_loss",
            "WORLD refused verb=inventory_judged error=unreasoned_loss",
        ]
    );
}

fn poor_purse() -> Inventory {
    inventory(
        "danny",
        OwnerKind::Character,
        &[("coins", 2), ("painting", 1), ("charcoal", 6)],
    )
    .with_kept("painting")
}

/// A wall study sold for `sale` coins, and `price` coins paid for five bundles of charcoal, in one
/// line: the coin appears twice, once up and once down.
fn sale_and_purchase(sale: i64, price: u64) -> Vec<InventoryDelta> {
    vec![
        losing("painting", Some(InventoryReason::Sold)),
        bought("coins", sale, &[("painting", 1)]),
        spent("coins", i64::try_from(price).unwrap()),
        bought("charcoal", 5, &[("coins", price)]),
    ]
}

#[test]
fn a_sale_and_a_purchase_in_one_line_net_the_coin_that_rises_and_falls() {
    // Five coins up for the sale, eight down for the charcoal: the coin is three down in all.
    let out = judged(&sale_and_purchase(5, 8), &[], &[]);
    assert!(out.refused.is_empty(), "{:?}", out.refused);
    assert_eq!(out.changes.len(), 3, "one change for each item");
    let (after, applied) = apply_changes(&purse(), &out.changes).unwrap();
    assert_eq!(after.item("coins").map(|held| held.count), Some(11));
    assert_eq!(after.item("painting").map(|held| held.count), Some(0));
    assert_eq!(after.item("charcoal").map(|held| held.count), Some(11));
    assert_eq!(applied.len(), 3);
    // The same amount up and down cancels: the coin is not changed at all.
    let even = judged(&sale_and_purchase(8, 8), &[], &[]);
    assert!(even.refused.is_empty());
    assert_eq!(even.changes.len(), 2, "the painting and the charcoal");
    let (after, _) = apply_changes(&purse(), &even.changes).unwrap();
    assert_eq!(after.item("coins").map(|held| held.count), Some(14));
}

#[test]
fn a_sale_and_a_purchase_whose_net_is_impossible_change_nothing() {
    let things: [String; 0] = [];
    let judged_poor = |deltas: &[InventoryDelta]| {
        judge_deltas(
            &poor_purse(),
            deltas,
            &GainContext {
                things: &things,
                lying: &[],
                searched: &[],
                known: &[],
                present: &[],
            },
        )
    };
    // The coin held, two, is not enough for a net of three down: the coin is refused, and the
    // purchase and the sale that leaned on it with it.
    let out = judged_poor(&sale_and_purchase(5, 8));
    assert!(out.changes.is_empty(), "{:?}", out.changes);
    assert_eq!(
        out.refused,
        [
            InventoryError::Insufficient {
                owner: "danny".to_owned(),
                item: "coins".to_owned(),
                have: 2,
                asked: 3
            },
            unsourced("charcoal"),
            unreasoned("painting"),
        ]
    );
    // Enough proceeds make the same purchase possible from the same purse.
    let funded = judged_poor(&sale_and_purchase(8, 8));
    assert!(funded.refused.is_empty(), "{:?}", funded.refused);
}

#[test]
fn entries_of_one_item_in_the_same_direction_merge_on_the_judged_path_only() {
    use InventoryReason::UsedUp;
    let merged = judged(
        &[delta("ochre", -1, UsedUp), delta("ochre", -2, UsedUp)],
        &[],
        &[],
    );
    assert!(merged.refused.is_empty());
    assert!(matches!(
        merged.changes[..],
        [InventoryChange::Consume { count: 3, .. }]
    ));
    let gains = judged(
        &[
            spent("coins", 2),
            bought("ochre", 1, &[("coins", 1)]),
            bought("ochre", 1, &[("coins", 1)]),
        ],
        &[],
        &[],
    );
    assert!(gains.refused.is_empty(), "{:?}", gains.refused);
    assert!(
        gains
            .changes
            .iter()
            .any(|change| matches!(change, InventoryChange::Add { count: 2, .. }))
    );
    // The explicit batch is operator input and still refuses an item twice.
    assert_eq!(
        apply_changes(&purse(), &[consume("ochre", 1), consume("ochre", 2)]).unwrap_err(),
        InventoryError::DuplicateItem {
            item: "ochre".to_owned()
        }
    );
}

#[tokio::test]
async fn a_sale_and_a_purchase_in_one_line_apply_through_the_host() {
    let host = host().await;
    let painting = json!({"id": "painting", "name": "painting", "look": "a small study",
        "use": "kept", "count": 1});
    let coins = json!({"id": "coins", "name": "coins", "look": "silver", "count": 14});
    let charcoal = json!({"id": "charcoal", "name": "charcoal", "look": "sticks", "count": 6});
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_SET,
            json!({"owner": "danny", "kind": "character", "items": [painting, coins, charcoal]}),
        )
        .await,
    );
    let taken = take_judged_changes(&host.state, "danny", &sale_and_purchase(5, 8), &[]);
    assert_eq!(taken.len(), 3);
    assert_eq!(
        held(&host, "danny").await,
        [
            ("painting".to_owned(), 0),
            ("coins".to_owned(), 11),
            ("charcoal".to_owned(), 11)
        ]
    );
    assert!(
        lines(&host).contains(
            &"WORLD inventory_changed owner=danny item=coins kind=consume before=14 after=11"
                .to_owned()
        )
    );
}

/// The entries of "I'll sell you my study for five coins, and I'll take five apples for them" as a
/// model may fill them: the sale's coin gain has no payment named, or the wrong one.
fn sale_and_apples(proceeds_paid_with: &[(&str, u64)]) -> Vec<InventoryDelta> {
    vec![
        InventoryDelta {
            to: Some("baker".to_owned()),
            ..losing("painting", Some(InventoryReason::Sold))
        },
        bought("coins", 5, proceeds_paid_with),
        spent("coins", 5),
        bought("apples", 5, &[("coins", 5)]),
    ]
}

#[test]
fn a_sale_whose_proceeds_name_no_payment_is_paired_with_it_and_applies_fully() {
    // The coin gain names nothing, or names the wrong thing: the sold item is paired with it.
    for named in [vec![], vec![("ochre", 1)], vec![("coins", 5)]] {
        let out = judged(&sale_and_apples(&named), &[], &["baker"]);
        assert!(out.refused.is_empty(), "{named:?} {:?}", out.refused);
        assert_eq!(out.repaired, ["painting"]);
        assert_eq!(
            out.changes.len(),
            2,
            "painting down, apples up, coins net zero"
        );
        let (after, _) = apply_changes(&purse(), &out.changes).unwrap();
        assert_eq!(after.item("painting").map(|held| held.count), Some(0));
        assert_eq!(after.item("coins").map(|held| held.count), Some(14));
        assert_eq!(after.item("apples").map(|held| held.count), Some(5));
    }
    // Already right: nothing to repair.
    let right = judged(&sale_and_apples(&[("painting", 1)]), &[], &["baker"]);
    assert!(right.refused.is_empty());
    assert!(right.repaired.is_empty());
}

#[test]
fn a_barter_with_no_coins_applies() {
    use InventoryReason::Sold;
    let out = judged(
        &[
            losing("painting", Some(Sold)),
            bought("apples", 5, &[("painting", 1)]),
        ],
        &[],
        &[],
    );
    assert!(out.refused.is_empty(), "{:?}", out.refused);
    assert!(out.repaired.is_empty());
    let (after, _) = apply_changes(&purse(), &out.changes).unwrap();
    assert_eq!(after.item("painting").map(|held| held.count), Some(0));
    assert_eq!(after.item("apples").map(|held| held.count), Some(5));
    assert_eq!(after.item("coins").map(|held| held.count), Some(14));
}

#[test]
fn a_sale_with_no_counterpart_in_the_line_is_still_refused() {
    use InventoryReason::Sold;
    // Nothing to pair the sold painting with: it is refused, and the purchase of the same deal
    // does not apply half of the line.
    let out = judged(
        &[
            losing("painting", Some(Sold)),
            spent("coins", 5),
            bought("apples", 5, &[("coins", 5)]),
        ],
        &[],
        &[],
    );
    assert!(out.repaired.is_empty());
    assert_eq!(out.refused, [unreasoned("painting")]);
    assert!(out.changes.is_empty(), "{:?}", out.changes);
    // Two gains that could be the proceeds: code does not guess between them.
    let two = judged(
        &[
            losing("painting", Some(Sold)),
            bought("coins", 3, &[]),
            bought("ochre", 1, &[]),
            spent("boards", 1),
            bought("apples", 5, &[("coins", 3), ("ochre", 1)]),
        ],
        &[],
        &[],
    );
    assert!(two.repaired.is_empty());
    assert!(two.refused.contains(&unreasoned("painting")));
}

/// The entries of run 8, a sale for five silver pennies and five sticks of charcoal bought with
/// them, as the model gave them: the sale's payment names the sold item with the price as its
/// count.
fn run_eight_line() -> Vec<InventoryDelta> {
    vec![
        InventoryDelta {
            to: Some("seller".to_owned()),
            ..losing("painting", Some(InventoryReason::Sold))
        },
        bought("coins", 5, &[("painting", 5)]),
        spent("coins", 5),
        bought("charcoal", 5, &[("coins", 5)]),
    ]
}

#[test]
fn a_sale_paid_with_the_price_as_its_count_applies_fully() {
    let out = judged(&run_eight_line(), &[], &["seller"]);
    assert!(out.refused.is_empty(), "{:?}", out.refused);
    assert_eq!(out.repaired, ["painting"]);
    let (after, _) = apply_changes(&purse(), &out.changes).unwrap();
    assert_eq!(after.item("painting").map(|held| held.count), Some(0));
    assert_eq!(after.item("coins").map(|held| held.count), Some(14));
    assert_eq!(after.item("charcoal").map(|held| held.count), Some(11));
}

#[test]
fn a_deal_that_cannot_apply_fully_applies_nothing() {
    // The purchase cannot be paid (this purse holds two coins): the sale and the proceeds do not
    // apply without it.
    let things: [String; 0] = [];
    let poor = judge_deltas(
        &poor_purse(),
        &sale_and_purchase(1, 9),
        &GainContext {
            things: &things,
            lying: &[],
            searched: &[],
            known: &[],
            present: &[],
        },
    );
    assert!(poor.changes.is_empty(), "{:?}", poor.changes);
    assert!(!poor.refused.is_empty());
    let broke = judged(&sale_and_purchase(5, 99), &[], &[]);
    assert!(broke.changes.is_empty(), "{:?}", broke.changes);
    // An entry of an item that takes no part in the deal is refused with it: the line is whole.
    let mut line = sale_and_purchase(5, 99);
    line.push(spent("ochre", 1));
    let mixed = judged(&line, &[], &[]);
    assert!(mixed.changes.is_empty(), "{:?}", mixed.changes);
}

#[test]
fn the_plain_deals_apply_with_correct_counts_or_refuse_whole() {
    use InventoryReason::Sold;
    let applied = |out: &Judged| {
        assert!(out.refused.is_empty(), "{:?}", out.refused);
        apply_changes(&purse(), &out.changes).unwrap().0
    };
    let count = |after: &Inventory, id: &str| after.item(id).map(|held| held.count);
    // A pure sale for coins.
    let sale = judged(
        &[
            losing("painting", Some(Sold)),
            bought("coins", 5, &[("painting", 1)]),
        ],
        &[],
        &[],
    );
    let after = applied(&sale);
    assert_eq!(
        (count(&after, "painting"), count(&after, "coins")),
        (Some(0), Some(19))
    );
    // A pure purchase with coins.
    let purchase = judged(
        &[spent("coins", 4), bought("charcoal", 2, &[("coins", 4)])],
        &[],
        &[],
    );
    let after = applied(&purchase);
    assert_eq!(
        (count(&after, "coins"), count(&after, "charcoal")),
        (Some(10), Some(8))
    );
    // A swap of one item for another.
    let swap = judged(
        &[
            losing("painting", Some(Sold)),
            bought("boards", 2, &[("painting", 1)]),
        ],
        &[],
        &[],
    );
    let after = applied(&swap);
    assert_eq!(
        (count(&after, "painting"), count(&after, "boards")),
        (Some(0), Some(6))
    );
    // A sale and a purchase with its proceeds, the sale's payment naming a larger count.
    let both = judged(&run_eight_line(), &[], &["seller"]);
    assert_eq!(count(&applied(&both), "charcoal"), Some(11));
    // The same deals with an item not held, too few of it, or too few coins refuse whole.
    for line in [
        vec![
            delta("sword", -1, Sold),
            bought("coins", 5, &[("sword", 1)]),
        ],
        vec![
            InventoryDelta {
                change: -3,
                ..losing("painting", Some(Sold))
            },
            bought("coins", 5, &[("painting", 3)]),
        ],
        vec![spent("coins", 40), bought("charcoal", 2, &[("coins", 40)])],
    ] {
        let out = judged(&line, &[], &[]);
        assert!(out.changes.is_empty(), "{line:?} {:?}", out.changes);
        assert!(!out.refused.is_empty());
    }
}

#[tokio::test]
async fn the_run_eight_line_applies_through_the_host_with_no_half_applied_deal() {
    let host = host().await;
    let painting = json!({"id": "painting", "name": "painting", "look": "a small study",
        "use": "kept", "count": 1});
    let coins = json!({"id": "coins", "name": "coins", "look": "silver", "count": 20});
    let charcoal = json!({"id": "charcoal", "name": "charcoal", "look": "sticks", "count": 6});
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_SET,
            json!({"owner": "danny", "kind": "character", "items": [painting, coins, charcoal]}),
        )
        .await,
    );
    let seller = ["seller".to_owned()];
    let taken = take_judged_changes(&host.state, "danny", &run_eight_line(), &seller);
    assert_eq!(
        taken.len(),
        2,
        "painting down, charcoal up, coins untouched"
    );
    assert_eq!(
        held(&host, "danny").await,
        [
            ("painting".to_owned(), 0),
            ("coins".to_owned(), 20),
            ("charcoal".to_owned(), 11)
        ]
    );
    // A deal that cannot apply fully applies nothing and says why.
    let broke = [spent("coins", 99), bought("charcoal", 5, &[("coins", 99)])];
    assert!(take_judged_changes(&host.state, "danny", &broke, &[]).is_empty());
    assert_eq!(held(&host, "danny").await[1], ("coins".to_owned(), 20));
    assert!(lines(&host).iter().any(|line| {
        line.starts_with("WORLD judged_entries owner=danny")
            && line.contains("refused=insufficient")
    }));
}

/// The entries of run 9, three coins for the study and a pigment and two boards for them, with
/// `pigment` and `boards` the payments the two goods name.
fn run_nine_line(pigment: u64, boards: u64) -> Vec<InventoryDelta> {
    vec![
        losing("painting", Some(InventoryReason::Sold)),
        bought("coins", 3, &[("painting", 1)]),
        spent("coins", 3),
        bought("ochre", 1, &[("coins", pigment)]),
        bought("boards", 2, &[("coins", boards)]),
    ]
}

#[test]
fn one_payment_split_between_two_goods_applies_and_named_in_full_for_each_applies_nothing() {
    let split = judged(&run_nine_line(2, 1), &[], &[]);
    assert!(split.refused.is_empty(), "{:?}", split.refused);
    let (after, _) = apply_changes(&purse(), &split.changes).unwrap();
    let count = |id: &str| after.item(id).map(|held| held.count);
    assert_eq!(
        (
            count("painting"),
            count("coins"),
            count("ochre"),
            count("boards")
        ),
        (Some(0), Some(14), Some(4), Some(6))
    );
    // Six coins named for three that go down: the second gain is refused, and the deal with it.
    let twice = judged(&run_nine_line(3, 3), &[], &[]);
    assert_eq!(twice.refused, [unsourced("boards")]);
    assert!(twice.changes.is_empty(), "{:?}", twice.changes);
}

/// What the painter held in run 9 move 16: ochre and lamp black, and none of the rest.
fn painters_shelf() -> Inventory {
    inventory(
        "danny",
        OwnerKind::Character,
        &[
            ("boards", 0),
            ("ochre", 1),
            ("lamp_black", 2),
            ("linseed_oil", 0),
            ("rags", 0),
        ],
    )
}

#[test]
fn a_line_of_uses_with_one_short_item_applies_none_of_them() {
    let things: [String; 0] = [];
    let judge = |uses: &[(&str, u64)]| {
        let deltas: Vec<InventoryDelta> = uses
            .iter()
            .map(|(item, count)| spent(item, i64::try_from(*count).unwrap()))
            .collect();
        judge_deltas(
            &painters_shelf(),
            &deltas,
            &GainContext {
                things: &things,
                lying: &[],
                searched: &[],
                known: &[],
                present: &[],
            },
        )
    };
    // The five uses of the line: a board, ochre, lamp black, oil and a rag.
    let all = judge(&[
        ("boards", 1),
        ("ochre", 1),
        ("lamp_black", 1),
        ("linseed_oil", 1),
        ("rags", 1),
    ]);
    assert_eq!(all.refused.len(), 3, "{:?}", all.refused);
    assert!(all.refused.iter().all(|error| matches!(
        error,
        InventoryError::Insufficient {
            have: 0,
            asked: 1,
            ..
        }
    )));
    assert!(
        all.changes.is_empty(),
        "no pigment is spent: {:?}",
        all.changes
    );
    // What the painter really holds applies, whole.
    let held = judge(&[("ochre", 1), ("lamp_black", 1)]);
    assert!(held.refused.is_empty());
    let (after, _) = apply_changes(&painters_shelf(), &held.changes).unwrap();
    assert_eq!(after.item("ochre").map(|item| item.count), Some(0));
    assert_eq!(after.item("lamp_black").map(|item| item.count), Some(1));
}

#[tokio::test]
async fn the_painted_line_of_run_nine_changes_nothing_through_the_host() {
    let host = host().await;
    let items: Vec<Value> = painters_shelf()
        .items
        .iter()
        .map(|item| {
            json!({"id": item.id, "name": item.name, "look": item.look, "count": item.count})
        })
        .collect();
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_SET,
            json!({"owner": "danny", "kind": "character", "items": items}),
        )
        .await,
    );
    let uses = ["boards", "ochre", "lamp_black", "linseed_oil", "rags"].map(|item| spent(item, 1));
    assert!(take_judged_changes(&host.state, "danny", &uses, &[]).is_empty());
    assert_eq!(
        held(&host, "danny").await,
        [
            ("boards".to_owned(), 0),
            ("ochre".to_owned(), 1),
            ("lamp_black".to_owned(), 2),
            ("linseed_oil".to_owned(), 0),
            ("rags".to_owned(), 0)
        ]
    );
}

#[test]
fn the_entries_token_is_ids_and_numbers_only_and_bounded() {
    let mut deal = sale_and_apples(&[]);
    deal[0].why = "free text with spaces".to_owned();
    deal[1].item = "Not An Id!".to_owned();
    let token = entries_token(&deal);
    assert_eq!(
        token,
        "painting:-1:sold:-:to=baker;?:+5:gained:exchange;coins:-5:used_up:-;\
         apples:+5:gained:exchange:pay=coins*5"
    );
    assert!(!token.contains(' '));
    let many = vec![delta("ochre", -1, InventoryReason::UsedUp); 45];
    assert!(entries_token(&many).ends_with(";+5"));
    assert_eq!(entries_token(&[]), "-");
}

#[tokio::test]
async fn a_judged_line_that_is_refused_or_repaired_logs_its_entries() {
    let host = host().await;
    let painting = json!({"id": "painting", "name": "painting", "look": "a small study",
        "use": "kept", "count": 1});
    let coins = json!({"id": "coins", "name": "coins", "look": "silver", "count": 20});
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_SET,
            json!({"owner": "danny", "kind": "character", "items": [painting, coins]}),
        )
        .await,
    );
    let baker = ["baker".to_owned()];
    // The run 7 shape applies fully, and says it was paired.
    let taken = take_judged_changes(&host.state, "danny", &sale_and_apples(&[]), &baker);
    assert_eq!(taken.len(), 2);
    assert_eq!(
        held(&host, "danny").await,
        [
            ("painting".to_owned(), 0),
            ("coins".to_owned(), 20),
            ("apples".to_owned(), 5)
        ]
    );
    // A refusal logs the entries and the keys.
    let none = take_judged_changes(
        &host.state,
        "danny",
        &[losing("coins", Some(InventoryReason::Lost))],
        &baker,
    );
    assert!(none.is_empty());
    let logged: Vec<String> = lines(&host)
        .into_iter()
        .filter(|line| line.starts_with("WORLD judged_entries"))
        .collect();
    assert_eq!(logged.len(), 2);
    assert!(logged[0].contains("owner=danny entries=painting:-1:sold:-:to=baker;"));
    assert!(logged[0].ends_with("refused=- repaired=painting"));
    assert!(logged[1].ends_with("entries=coins:-1:lost:- refused=unreasoned_loss repaired=-"));
}

#[tokio::test]
async fn an_offer_moves_nothing_and_an_accepted_deal_moves_both_ways_at_once_or_not_at_all() {
    use super::inventory::{DealRecord, DealState, settle_deal};
    let host = host().await;
    seed(
        &host,
        "hero-6",
        "character",
        &[("painting_01", 1), ("coins", 20)],
    )
    .await;
    seed(
        &host,
        "fruit_vendor",
        "character",
        &[("apples", 30), ("coins", 40)],
    )
    .await;
    let present = vec!["fruit_vendor".to_owned(), "hero-6".to_owned()];
    let count = |id: &str, count: u64| ItemCount {
        item: id.to_owned(),
        count,
    };
    let deal =
        |with: &str, state: DealState, gives: Vec<ItemCount>, gets: Vec<ItemCount>| DealRecord {
            with: with.to_owned(),
            state,
            gives,
            gets,
        };
    // An offer opens terms and moves nothing.
    let offer = deal(
        "fruit_vendor",
        DealState::Offer,
        vec![count("painting_01", 1)],
        vec![count("coins", 5)],
    );
    assert!(settle_deal(&host.state, "hero-6", &offer, &present).is_empty());
    // Terms stand only when the other side agrees: their proposer cannot accept them.
    let own = deal("fruit_vendor", DealState::Accept, Vec::new(), Vec::new());
    assert!(
        super::inventory::deal_miss(&host.state, "hero-6", &own, &present)
            .is_some_and(|miss| miss.contains("only fruit_vendor can accept"))
    );
    assert_eq!(
        held(&host, "hero-6").await,
        [("painting_01".to_owned(), 1), ("coins".to_owned(), 20)]
    );
    // A counter naming more than its side holds does not stand: nothing opens or moves.
    let too_much = deal(
        "hero-6",
        DealState::Counter,
        vec![count("apples", 99)],
        vec![count("painting_01", 1)],
    );
    assert!(settle_deal(&host.state, "fruit_vendor", &too_much, &present).is_empty());
    // A counter replaces the open terms; the accept settles them as they stand.
    let counter = deal(
        "hero-6",
        DealState::Counter,
        vec![count("apples", 12), count("coins", 2)],
        vec![count("painting_01", 1)],
    );
    assert!(settle_deal(&host.state, "fruit_vendor", &counter, &present).is_empty());
    let accept = deal("fruit_vendor", DealState::Accept, Vec::new(), Vec::new());
    let moved = settle_deal(&host.state, "hero-6", &accept, &present);
    assert_eq!(moved.len(), 6, "{moved:?}");
    assert_eq!(
        held(&host, "fruit_vendor").await,
        [
            ("apples".to_owned(), 18),
            ("coins".to_owned(), 38),
            ("painting_01".to_owned(), 1)
        ]
    );
    let hero = held(&host, "hero-6").await;
    assert!(hero.contains(&("apples".to_owned(), 12)), "{hero:?}");
    assert!(hero.contains(&("coins".to_owned(), 22)), "{hero:?}");
    assert!(hero.contains(&("painting_01".to_owned(), 0)), "{hero:?}");
    // Nothing is open once settled: a second accept does not stand.
    assert!(settle_deal(&host.state, "hero-6", &accept, &present).is_empty());
    let log = lines(&host);
    let deals: Vec<&String> = log
        .iter()
        .filter(|line| line.starts_with("WORLD deal"))
        .collect();
    assert_eq!(
        deals,
        [
            "WORLD deal_open state=offer owner=hero-6 with=fruit_vendor gives=painting_01*1 \
             gets=coins*5",
            "WORLD deal_invalid owner=fruit_vendor with=hero-6 state=counter",
            "WORLD deal_open state=counter owner=fruit_vendor with=hero-6 \
             gives=apples*12|coins*2 gets=painting_01*1",
            "WORLD deal_settled owner=hero-6 with=fruit_vendor gives=painting_01*1 \
             gets=apples*12|coins*2 wares_cp=0 coins_cp=0",
            "WORLD deal_invalid owner=hero-6 with=fruit_vendor state=accept",
        ]
    );
}

#[tokio::test]
async fn a_trader_is_stocked_as_a_shop_on_the_first_arrival_and_keeps_its_stock_after() {
    use super::inventory::ShopStock;
    use super::request::ArriveRequest;
    let host = host().await;
    let arrive = |id: &str| ArriveRequest {
        place: df_content::world_bible::Place {
            id: id.to_owned(),
            name: "a market".to_owned(),
            description: "Mood: busy.".to_owned(),
            stalls: Vec::new(),
            things: Vec::new(),
        },
        feature: None,
        shops: vec![ShopStock {
            owner: "fruit_vendor".to_owned(),
            wares: vec![InventoryItem {
                price_cp: Some(3),
                ..item("apples", 40)
            }],
            coin: Some(item("silver_penny", 30)),
        }],
    };
    let _: Value = post_json(
        host.port,
        super::routes::path::WORLD_ARRIVE,
        &arrive("market-1"),
    )
    .await
    .unwrap();
    // The trader's till can make change: standard coins beside its own (`bag::with_till`).
    assert_eq!(
        held(&host, "fruit_vendor").await,
        [
            ("apples".to_owned(), 40),
            ("silver_penny".to_owned(), 30),
            ("copper-piece".to_owned(), 20),
            ("silver-piece".to_owned(), 20),
            ("gold-piece".to_owned(), 10),
        ]
    );
    seed(
        &host,
        "fruit_vendor",
        "shop",
        &[("apples", 28), ("silver_penny", 32)],
    )
    .await;
    let _: Value = post_json(
        host.port,
        super::routes::path::WORLD_ARRIVE,
        &arrive("market-2"),
    )
    .await
    .unwrap();
    // Stock kept from before wares had prices is priced, not quoted at nothing.
    assert_eq!(
        held(&host, "fruit_vendor").await[0],
        ("apples".to_owned(), 28)
    );
    let priced = done(owner_view(&host, "fruit_vendor").await)
        .inventory
        .items;
    assert_eq!(priced[0].price_cp, Some(3));
    assert_eq!(priced[1].price_cp, None, "the coin has no price");
    let _: Value = post_json(
        host.port,
        super::routes::path::WORLD_ARRIVE,
        &arrive("market-3"),
    )
    .await
    .unwrap();
    let log = lines(&host);
    assert!(log.contains(&"WORLD shop_stocked owner=fruit_vendor items=2 coins=30".to_owned()));
    assert!(log.contains(&"WORLD shop_repriced owner=fruit_vendor items=1".to_owned()));
    assert!(log.contains(&"WORLD shop_kept owner=fruit_vendor".to_owned()));
}

#[tokio::test]
async fn a_trader_met_again_gains_the_wares_the_place_shows_and_cannot_sell_what_is_gone() {
    use df_rules::coins::Denomination::Cp;

    use super::inventory::{DealState, ShopStock, settle_deal, settle_refusal};
    use super::request::ArriveRequest;
    let host = host().await;
    let priced = |id: &str, count: u64, price_cp: u64| InventoryItem {
        price_cp: Some(price_cp),
        ..item(id, count)
    };
    let arrive = |id: &str, wares: Vec<InventoryItem>| ArriveRequest {
        place: df_content::world_bible::Place {
            id: id.to_owned(),
            name: "a market".to_owned(),
            description: "Mood: busy.".to_owned(),
            stalls: Vec::new(),
            things: Vec::new(),
        },
        feature: None,
        shops: vec![ShopStock {
            owner: "fruit_vendor".to_owned(),
            wares,
            coin: None,
        }],
    };
    for (place, wares) in [
        ("market-1", vec![priced("apples", 10, 3)]),
        // The next plate shows pears on the stall as well.
        (
            "market-2",
            vec![priced("apples", 40, 3), priced("pears", 6, 4)],
        ),
    ] {
        let _: Value = post_json(
            host.port,
            super::routes::path::WORLD_ARRIVE,
            &arrive(place, wares),
        )
        .await
        .unwrap();
    }
    let stock = held(&host, "fruit_vendor").await;
    // What was kept keeps its count; what the place now shows and was never held is added.
    assert!(stock.contains(&("apples".to_owned(), 10)), "{stock:?}");
    assert!(stock.contains(&("pears".to_owned(), 6)), "{stock:?}");
    assert!(lines(&host).contains(&"WORLD shop_wares_added owner=fruit_vendor items=1".to_owned()));
    // Sold out between the offer and the accept: the settle is refused with why, nothing moves.
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_SET,
            json!({"owner": "hero-11", "kind": "character",
                   "items": [coin_item("copper-piece", 6, "cp")]}),
        )
        .await,
    );
    let present = vec!["fruit_vendor".to_owned(), "hero-11".to_owned()];
    let offer = deal_of(
        "fruit_vendor",
        DealState::Offer,
        vec![said(6, Cp)],
        vec![ItemCount {
            item: "apples".to_owned(),
            count: 2,
        }],
    );
    settle_deal(&host.state, "hero-11", &offer, &present);
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_SET,
            json!({"owner": "fruit_vendor", "kind": "shop", "items": [priced("apples", 0, 3)]}),
        )
        .await,
    );
    let open = host
        .state
        .deals()
        .between("hero-11", "fruit_vendor")
        .unwrap();
    assert_eq!(settle_refusal(&host.state, &open), Some("insufficient"));
    let accept = deal_of("hero-11", DealState::Accept, Vec::new(), Vec::new());
    assert!(settle_deal(&host.state, "fruit_vendor", &accept, &present).is_empty());
    assert_eq!(
        held(&host, "hero-11").await,
        [("copper-piece".to_owned(), 6)]
    );
    assert!(lines(&host).contains(
        &"WORLD deal_dropped owner=fruit_vendor with=hero-11 reason=insufficient".to_owned()
    ));
}

#[tokio::test]
async fn an_accept_naming_other_terms_is_a_counter_and_settled_terms_are_not_offered_again() {
    use super::inventory::{DealRecord, DealState, settle_deal};
    let host = host().await;
    seed(&host, "hero-6", "character", &[("coins", 20)]).await;
    seed(
        &host,
        "pigment_vendor",
        "character",
        &[("boards", 10), ("coins", 5)],
    )
    .await;
    let present = vec!["pigment_vendor".to_owned(), "hero-6".to_owned()];
    let count = |id: &str, count: u64| ItemCount {
        item: id.to_owned(),
        count,
    };
    let deal = |with: &str, state, gives: Vec<ItemCount>, gets: Vec<ItemCount>| DealRecord {
        with: with.to_owned(),
        state,
        gives,
        gets,
    };
    let offer = deal(
        "pigment_vendor",
        DealState::Offer,
        vec![count("coins", 3)],
        vec![count("boards", 3)],
    );
    settle_deal(&host.state, "hero-6", &offer, &present);
    // "Five silver it is": the seller's accept names five, not the open three.
    let five = deal(
        "hero-6",
        DealState::Accept,
        vec![count("boards", 3)],
        vec![count("coins", 5)],
    );
    assert!(settle_deal(&host.state, "pigment_vendor", &five, &present).is_empty());
    let accept = deal("pigment_vendor", DealState::Accept, Vec::new(), Vec::new());
    assert_eq!(
        settle_deal(&host.state, "hero-6", &accept, &present).len(),
        4
    );
    assert!(
        held(&host, "hero-6")
            .await
            .contains(&("coins".to_owned(), 15))
    );
    // The closing "thanks" judged as the same terms again opens nothing.
    let again = deal(
        "hero-6",
        DealState::Offer,
        vec![count("boards", 3)],
        vec![count("coins", 5)],
    );
    assert!(
        super::inventory::deal_miss(&host.state, "pigment_vendor", &again, &present)
            .is_some_and(|miss| miss.contains("just settled"))
    );
    let log = lines(&host);
    assert!(
        log.iter()
            .any(|line| line.starts_with("WORLD deal_accept_differs"))
    );
}

#[tokio::test]
async fn an_accept_naming_only_coins_settles_open_goods_terms() {
    use super::inventory::{DealRecord, DealState, settle_deal, unsettled_accept};
    let host = host().await;
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_SET,
            json!({
                "owner": "hero-6",
                "kind": "character",
                "items": [coin_item("gold-piece", 10, "gp")]
            }),
        )
        .await,
    );
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_SET,
            json!({
                "owner": "spice_seller",
                "kind": "shop",
                "items": [
                    coin_item("gold-piece", 5, "gp"),
                    {
                        "id": "saffron-pouch",
                        "name": "Saffron Pouch",
                        "look": "red-gold threads",
                        "use": "kept",
                        "count": 4,
                        "price_cp": 200
                    }
                ]
            }),
        )
        .await,
    );
    let present = vec!["spice_seller".to_owned(), "hero-6".to_owned()];
    let count = |id: &str, count: u64| ItemCount {
        item: id.to_owned(),
        count,
    };
    let offer = DealRecord {
        with: "spice_seller".to_owned(),
        state: DealState::Offer,
        gives: vec![count("gold-piece", 4)],
        gets: vec![count("saffron-pouch", 2)],
    };
    settle_deal(&host.state, "hero-6", &offer, &present);
    // Seller accepts naming only the coin payment, without repeating the goods.
    let accept = DealRecord {
        with: "hero-6".to_owned(),
        state: DealState::Accept,
        gives: Vec::new(),
        gets: vec![count("gold-piece", 4)],
    };
    assert_eq!(
        unsettled_accept(&host.state, "spice_seller", &accept, &present),
        None
    );
    let applied = settle_deal(&host.state, "spice_seller", &accept, &present);
    assert_eq!(applied.len(), 4);
    let hero_bag = held(&host, "hero-6").await;
    assert!(hero_bag.contains(&("gold-piece".to_owned(), 6)));
    assert!(hero_bag.contains(&("saffron-pouch".to_owned(), 2)));
}

/// A coin item of `coin` (`cp`..`pp`), as an inventory's JSON holds it.
fn coin_item(id: &str, count: u64, coin: &str) -> Value {
    json!({"id": id, "name": id.replace('-', " "), "look": "struck coins", "use": "consumed",
           "count": count, "coin": coin})
}

/// The hero of the explore run (only gold) and a produce seller with apples at 3 cp and, when
/// `till` is set, a till that can make change (`bag::with_till`'s coins).
async fn produce_stall(host: &Running, hero_coins: Value, till: bool) {
    let _: Changed = done(
        post(
            host,
            path::INVENTORY_SET,
            json!({"owner": "hero-11", "kind": "character", "items": [hero_coins]}),
        )
        .await,
    );
    let mut stock = vec![
        json!({"id": "apple", "name": "apples", "look": "red apples",
                                "use": "consumed", "count": 10, "price_cp": 3}),
    ];
    if till {
        stock.extend([
            coin_item("copper-piece", 20, "cp"),
            coin_item("silver-piece", 20, "sp"),
            coin_item("gold-piece", 10, "gp"),
        ]);
    }
    let _: Changed = done(
        post(
            host,
            path::INVENTORY_SET,
            json!({"owner": "produce_vendor", "kind": "shop", "items": stock}),
        )
        .await,
    );
}

fn deal_of(
    with: &str,
    state: super::inventory::DealState,
    gives: Vec<ItemCount>,
    gets: Vec<ItemCount>,
) -> super::inventory::DealRecord {
    super::inventory::DealRecord {
        with: with.to_owned(),
        state,
        gives,
        gets,
    }
}

fn apples(count: u64) -> ItemCount {
    ItemCount {
        item: "apple".to_owned(),
        count,
    }
}

/// `amount` of `coin` as said, in a deal's terms.
fn said(amount: u64, coin: df_rules::coins::Denomination) -> ItemCount {
    super::inventory::CoinAmount { amount, coin }.terms()
}

fn inventory_lines(host: &Running) -> Vec<String> {
    host.state
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|line| line.text)
        .filter(|text| text.starts_with("INVENTORY deal"))
        .collect()
}

#[test]
fn a_ware_is_priced_in_its_own_value_never_rounded_into_the_largest_coin() {
    use super::inventory::prices_in_coin;
    let priced = |id: &str, price_cp: u64| InventoryItem {
        price_cp: Some(price_cp),
        ..item(id, 5)
    };
    let gold = InventoryItem {
        coin: Some(df_rules::coins::Denomination::Gp),
        ..item("gold-piece", 10)
    };
    let prices = prices_in_coin(&[
        priced("apple", 3),
        priced("lamp", 50),
        priced("rope", 150),
        gold,
    ]);
    assert_eq!(
        serde_json::to_value(&prices).unwrap(),
        json!([
            {"item": "apple", "price_cp": 3, "price": {"amount": 3, "coin": "cp"}},
            {"item": "lamp", "price_cp": 50, "price": {"amount": 5, "coin": "sp"}},
            {"item": "rope", "price_cp": 150, "price": {"amount": 15, "coin": "sp"}},
        ])
    );
}

#[tokio::test]
async fn six_copper_from_a_purse_of_gold_is_six_copper_and_settles_with_the_change() {
    use df_rules::coins::Denomination::Cp;

    use super::inventory::{DealState, settle_deal, settle_refusal, terms_facts};
    let host = host().await;
    produce_stall(&host, coin_item("gold-piece", 78, "gp"), true).await;
    let present = vec!["produce_vendor".to_owned(), "hero-11".to_owned()];
    // "Six copper it is, here you go. I'll take the two apples."
    let offer = deal_of(
        "produce_vendor",
        DealState::Offer,
        vec![said(6, Cp)],
        vec![apples(2)],
    );
    assert!(settle_deal(&host.state, "hero-11", &offer, &present).is_empty());
    let open = host
        .state
        .deals()
        .between("hero-11", "produce_vendor")
        .unwrap();
    // Stored as six copper, never as six of the gold the purse holds.
    assert_eq!(open.gives, [said(6, Cp)]);
    let facts = terms_facts(&host.state, "hero-11", &open.gives);
    assert_eq!(
        serde_json::to_value(&facts).unwrap(),
        json!({"goods": [], "coins": [{"amount": 6, "coin": "cp"}], "wares_cp": 0,
               "coins_cp": 6})
    );
    assert_eq!(settle_refusal(&host.state, &open), None);
    // "There we are, neighbor. Two apples for six copper.": the open terms, so they settle.
    let accept = deal_of(
        "hero-11",
        DealState::Accept,
        vec![apples(2)],
        vec![said(6, Cp)],
    );
    let moved = settle_deal(&host.state, "produce_vendor", &accept, &present);
    assert!(!moved.is_empty());
    let hero = held(&host, "hero-11").await;
    for kept in [
        ("gold-piece", 77),
        ("apple", 2),
        ("silver-piece", 9),
        ("copper-piece", 4),
    ] {
        assert!(hero.contains(&(kept.0.to_owned(), kept.1)), "{hero:?}");
    }
    let vendor = held(&host, "produce_vendor").await;
    for kept in [
        ("apple", 8),
        ("copper-piece", 16),
        ("silver-piece", 11),
        ("gold-piece", 11),
    ] {
        assert!(vendor.contains(&(kept.0.to_owned(), kept.1)), "{vendor:?}");
    }
    let log = lines(&host);
    assert!(
        log.contains(
            &"WORLD deal_open state=offer owner=hero-11 with=produce_vendor \
              gives=copper-piece*6 gets=apple*2"
                .to_owned()
        ),
        "{log:?}"
    );
    assert!(
        log.contains(
            &"WORLD deal_settled owner=produce_vendor with=hero-11 gives=apple*2 \
              gets=copper-piece*6 wares_cp=6 coins_cp=6"
                .to_owned()
        ),
        "{log:?}"
    );
    assert!(!log.iter().any(|line| line.contains("deal_accept_differs")));
    let paid = inventory_lines(&host);
    assert_eq!(paid.len(), 1, "{paid:?}");
    assert!(
        paid[0].starts_with(
            "INVENTORY deal owner=hero-11 with=produce_vendor payer=hero-11 cp=6 \
             handed_cp=100 change_cp=94 coins_before=7800 coins_after=7794 weight="
        ),
        "{paid:?}"
    );
    assert_eq!(host.state.deals().settled_of("hero-11").len(), 1);
}

#[tokio::test]
async fn an_accept_settles_the_open_price_whatever_money_it_names_and_a_counter_puts_another() {
    use df_rules::coins::Denomination::{Cp, Sp};

    use super::inventory::{DealState, settle_deal};
    let host = host().await;
    produce_stall(&host, coin_item("silver-piece", 5, "sp"), true).await;
    let present = vec!["produce_vendor".to_owned(), "hero-11".to_owned()];
    let offer = deal_of(
        "produce_vendor",
        DealState::Offer,
        vec![said(2, Sp)],
        vec![apples(4)],
    );
    settle_deal(&host.state, "hero-11", &offer, &present);
    // "Thirty copper and they're yours.": Jev reads another price as a counter at it.
    let thirty = deal_of(
        "hero-11",
        DealState::Counter,
        vec![apples(4)],
        vec![said(30, Cp)],
    );
    assert!(settle_deal(&host.state, "produce_vendor", &thirty, &present).is_empty());
    // "Fine, thirty it is. Here's five silver.": an accept's money is the coin handed, never its
    // terms, so the open thirty copper is what settles.
    let tendered = deal_of(
        "produce_vendor",
        DealState::Accept,
        vec![said(5, Sp)],
        vec![apples(4)],
    );
    assert!(!settle_deal(&host.state, "hero-11", &tendered, &present).is_empty());
    let hero = held(&host, "hero-11").await;
    assert!(hero.contains(&("silver-piece".to_owned(), 2)), "{hero:?}");
    assert!(hero.contains(&("apple".to_owned(), 4)), "{hero:?}");
    let deals: Vec<String> = lines(&host)
        .into_iter()
        .filter(|line| line.starts_with("WORLD deal"))
        .collect();
    assert_eq!(
        deals,
        [
            // Two silver for four apples the stall prices at 12 cp: the coins are what is
            // handed, and the offer is the price.
            "WORLD deal_tendered owner=hero-11 with=produce_vendor named_cp=20 price_cp=12",
            "WORLD deal_open state=offer owner=hero-11 with=produce_vendor gives=copper-piece*12 \
             gets=apple*4",
            "WORLD deal_open state=counter owner=produce_vendor with=hero-11 gives=apple*4 \
             gets=copper-piece*30",
            "WORLD deal_settled owner=hero-11 with=produce_vendor gives=copper-piece*30 \
             gets=apple*4 wares_cp=12 coins_cp=30",
        ]
    );
    assert!(inventory_lines(&host)[0].starts_with(
        "INVENTORY deal owner=produce_vendor with=hero-11 payer=hero-11 cp=30 handed_cp=30 \
             change_cp=0 coins_before=50 coins_after=20 "
    ));
}

#[tokio::test]
async fn a_counter_never_turns_the_terms_around_and_a_gift_ends_open_terms() {
    use df_rules::coins::Denomination::Gp;

    use super::inventory::{DealState, deal_miss, settle_deal};
    let host = host().await;
    produce_stall(&host, coin_item("gold-piece", 78, "gp"), true).await;
    let present = vec!["produce_vendor".to_owned(), "hero-11".to_owned()];
    let offer = deal_of(
        "produce_vendor",
        DealState::Offer,
        vec![said(1, Gp)],
        vec![apples(2)],
    );
    settle_deal(&host.state, "hero-11", &offer, &present);
    // Host 43: the seller's counter judged as her paying the gold and getting the goods.
    let swapped = deal_of(
        "hero-11",
        DealState::Counter,
        vec![said(1, Gp)],
        vec![apples(2)],
    );
    assert!(
        deal_miss(&host.state, "produce_vendor", &swapped, &present)
            .is_some_and(|miss| miss.contains("turns the open terms with hero-11 around")),
    );
    // A gift gives at once, asks nothing back, and ends the open terms.
    let gift = deal_of(
        "produce_vendor",
        DealState::Gift,
        vec![said(1, Gp)],
        Vec::new(),
    );
    assert!(!settle_deal(&host.state, "hero-11", &gift, &present).is_empty());
    assert!(
        host.state
            .deals()
            .between("hero-11", "produce_vendor")
            .is_none()
    );
    let log = lines(&host);
    assert!(
        log.contains(
            &"WORLD deal_dropped owner=hero-11 with=produce_vendor reason=gift".to_owned()
        )
    );
    assert!(log.contains(
        &"WORLD deal_gift owner=hero-11 with=produce_vendor gives=gold-piece*1".to_owned()
    ));
    assert!(
        held(&host, "hero-11")
            .await
            .contains(&("gold-piece".to_owned(), 77))
    );
    // A gift that asks something back is no gift.
    let asking = deal_of(
        "produce_vendor",
        DealState::Gift,
        vec![said(1, Gp)],
        vec![apples(1)],
    );
    assert!(deal_miss(&host.state, "hero-11", &asking, &present).is_some());
}

#[tokio::test]
async fn a_shops_wares_are_never_settled_for_nothing() {
    use super::inventory::{DealState, settle_deal, settle_refusal};
    let host = host().await;
    produce_stall(&host, coin_item("gold-piece", 78, "gp"), true).await;
    let present = vec!["produce_vendor".to_owned(), "hero-11".to_owned()];
    // Host 49: her ten apples opened with no price at all, and accepted.
    let free = deal_of("hero-11", DealState::Offer, vec![apples(10)], Vec::new());
    settle_deal(&host.state, "produce_vendor", &free, &present);
    let open = host
        .state
        .deals()
        .between("hero-11", "produce_vendor")
        .unwrap();
    assert_eq!(settle_refusal(&host.state, &open), Some("not_for_sale"));
    let accept = deal_of("produce_vendor", DealState::Accept, Vec::new(), Vec::new());
    assert!(settle_deal(&host.state, "hero-11", &accept, &present).is_empty());
    assert_eq!(
        held(&host, "hero-11").await,
        [("gold-piece".to_owned(), 78)]
    );
    assert!(lines(&host).contains(
        &"WORLD deal_dropped owner=hero-11 with=produce_vendor reason=not_for_sale".to_owned()
    ));
}

#[tokio::test]
async fn terms_the_books_refuse_never_settle_and_leave_no_settled_fact() {
    use df_rules::coins::Denomination::{Cp, Gp};

    use super::inventory::{DealState, deal_miss, settle_deal, settle_refusal};
    let host = host().await;
    // A seller with no till cannot make change for a gold piece.
    produce_stall(&host, coin_item("gold-piece", 1, "gp"), false).await;
    let present = vec!["produce_vendor".to_owned(), "hero-11".to_owned()];
    // More than the purse holds does not stand as terms at all.
    let dear = deal_of(
        "produce_vendor",
        DealState::Offer,
        vec![said(2, Gp)],
        vec![apples(2)],
    );
    assert_eq!(
        deal_miss(&host.state, "hero-11", &dear, &present).as_deref(),
        Some("deal.gives names coins worth 200 cp, and hero-11 holds coins worth 100 cp")
    );
    let offer = deal_of(
        "produce_vendor",
        DealState::Offer,
        vec![said(6, Cp)],
        vec![apples(2)],
    );
    settle_deal(&host.state, "hero-11", &offer, &present);
    let open = host
        .state
        .deals()
        .between("hero-11", "produce_vendor")
        .unwrap();
    assert_eq!(settle_refusal(&host.state, &open), Some("no_change"));
    let accept = deal_of("hero-11", DealState::Accept, Vec::new(), Vec::new());
    assert!(settle_deal(&host.state, "produce_vendor", &accept, &present).is_empty());
    assert!(host.state.deals().settled_of("hero-11").is_empty());
    assert!(
        host.state
            .deals()
            .between("hero-11", "produce_vendor")
            .is_none()
    );
    assert_eq!(held(&host, "hero-11").await, [("gold-piece".to_owned(), 1)]);
    assert!(lines(&host).contains(
        &"WORLD deal_dropped owner=produce_vendor with=hero-11 reason=no_change".to_owned()
    ));
    assert!(inventory_lines(&host).is_empty());
    // A refusal settles nothing either.
    settle_deal(&host.state, "hero-11", &offer, &present);
    let refuse = deal_of("hero-11", DealState::Refuse, Vec::new(), Vec::new());
    assert!(settle_deal(&host.state, "produce_vendor", &refuse, &present).is_empty());
    assert!(host.state.deals().settled_of("hero-11").is_empty());
}

#[tokio::test]
async fn an_item_is_priced_once_from_the_runner_and_a_price_it_has_stays() {
    let host = host().await;
    seed(&host, "wren", "character", &[("ochre", 2)]).await;
    let add = json!({"owner": "wren", "item": "painting-01", "count": 1,
        "name": "a study of a gate", "look": "a small oil study", "use": "kept", "price_cp": 50});
    let _: Changed = done(post(&host, path::INVENTORY_ADD, add).await);
    let price =
        |item: &str, price_cp: u64| json!({"owner": "wren", "item": item, "price_cp": price_cp});
    let kept: super::inventory::request::Priced =
        done(post(&host, path::INVENTORY_PRICE, price("painting-01", 80)).await);
    assert_eq!(
        (kept.price_cp, kept.set),
        (50, false),
        "the price it was added with stays"
    );
    let set: super::inventory::request::Priced =
        done(post(&host, path::INVENTORY_PRICE, price("ochre", 3)).await);
    assert_eq!((set.price_cp, set.set), (3, true));
    let view = done(owner_view(&host, "wren").await);
    assert_eq!(
        view.inventory.item("ochre").and_then(|item| item.price_cp),
        Some(3)
    );
    let missing: InventoryReply<super::inventory::request::Priced> =
        post(&host, path::INVENTORY_PRICE, price("rope", 3)).await;
    assert_eq!(refusal(missing).key(), "unknown_item");
    let log: Vec<String> = host
        .state
        .log()
        .newest(1_000)
        .iter()
        .map(|event| event.text.clone())
        .collect();
    assert!(
        log.iter()
            .any(|line| line == "WORLD inventory_priced owner=wren item=ochre price_cp=3")
    );
    assert!(log.iter().any(|line| {
        line == "WORLD inventory_priced owner=wren item=painting-01 price_cp=50 kept=yes"
    }));
    let InventoryCommand::Price(asked) =
        parse_inventory(&split_words("price wren ochre 3 why=market").unwrap()).unwrap()
    else {
        panic!("a price");
    };
    assert_eq!((asked.price_cp, asked.why.as_str()), (3, "market"));
    let InventoryCommand::Add(added) =
        parse_inventory(&split_words("add wren rope 1 price=4").unwrap()).unwrap()
    else {
        panic!("an add");
    };
    assert_eq!(added.price_cp, Some(4));
    assert!(super::inventory::cli::INVENTORY_USAGE.contains("[price=<cp>]"));
    assert!(super::inventory::cli::INVENTORY_USAGE.contains("world inventory price "));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_accept_the_table_could_not_save_leaves_the_offer_open_and_it_settles_when_retried() {
    use super::inventory::{DealRecord, DealState, settle_deal};
    use crate::engine::request::{ChaosRequest, CommitFault};
    let host = host().await;
    seed(
        &host,
        "hero-6",
        "character",
        &[("painting_01", 1), ("coins", 20)],
    )
    .await;
    seed(
        &host,
        "fruit_vendor",
        "character",
        &[("apples", 30), ("coins", 40)],
    )
    .await;
    let present = vec!["fruit_vendor".to_owned(), "hero-6".to_owned()];
    let count = |id: &str, count: u64| ItemCount {
        item: id.to_owned(),
        count,
    };
    let offer = DealRecord {
        with: "fruit_vendor".to_owned(),
        state: DealState::Offer,
        gives: vec![count("painting_01", 1)],
        gets: vec![count("coins", 5)],
    };
    let accept = DealRecord {
        with: "hero-6".to_owned(),
        state: DealState::Accept,
        gives: Vec::new(),
        gets: Vec::new(),
    };
    let state = std::sync::Arc::clone(&host.state);
    let settle = |owner: &'static str, deal: DealRecord| {
        let (state, present) = (std::sync::Arc::clone(&state), present.clone());
        tokio::task::spawn_blocking(move || settle_deal(&state, owner, &deal, &present))
    };
    assert!(settle("hero-6", offer).await.unwrap().is_empty());
    assert!(
        host.state
            .deals()
            .between("hero-6", "fruit_vendor")
            .is_some()
    );
    host.state
        .engine()
        .expect("the host's owner")
        .chaos(ChaosRequest::Commit {
            fault: CommitFault::Unavailable,
            count: 1,
        })
        .await
        .expect("scripted");

    // The save is refused: nothing moved and the offer is still open to be accepted again.
    let refused = settle("fruit_vendor", accept.clone()).await.unwrap();

    assert!(refused.is_empty());
    assert!(
        host.state
            .deals()
            .between("hero-6", "fruit_vendor")
            .is_some(),
        "the offer is not consumed by a save that did not happen"
    );
    assert_eq!(
        held(&host, "hero-6").await,
        [("painting_01".to_owned(), 1), ("coins".to_owned(), 20)]
    );
    assert!(
        lines(&host)
            .iter()
            .any(|line| line.starts_with("WORLD deal_kept owner=fruit_vendor")),
        "{:?}",
        lines(&host)
    );
    // The owner backs off from the failed write for a while; the same acceptance then settles.
    let mut moved = Vec::new();
    for _ in 0..80 {
        moved = settle("fruit_vendor", accept.clone()).await.unwrap();
        if !moved.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    assert!(!moved.is_empty(), "the accept settles when it is repeated");
    assert!(
        host.state
            .deals()
            .between("hero-6", "fruit_vendor")
            .is_none()
    );
    let hero = held(&host, "hero-6").await;
    assert!(hero.contains(&("painting_01".to_owned(), 0)), "{hero:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_accept_whose_checkpoint_the_store_refused_for_good_leaves_the_offer_open() {
    use super::inventory::{DealRecord, DealState, settle_deal};
    use crate::engine::request::{ChaosRequest, CommitFault};
    let host = host().await;
    seed(
        &host,
        "hero-6",
        "character",
        &[("painting_01", 1), ("coins", 20)],
    )
    .await;
    seed(
        &host,
        "fruit_vendor",
        "character",
        &[("apples", 30), ("coins", 40)],
    )
    .await;
    let present = vec!["fruit_vendor".to_owned(), "hero-6".to_owned()];
    let offer = DealRecord {
        with: "fruit_vendor".to_owned(),
        state: DealState::Offer,
        gives: vec![ItemCount {
            item: "painting_01".to_owned(),
            count: 1,
        }],
        gets: vec![ItemCount {
            item: "coins".to_owned(),
            count: 5,
        }],
    };
    let accept = DealRecord {
        with: "hero-6".to_owned(),
        state: DealState::Accept,
        gives: Vec::new(),
        gets: Vec::new(),
    };
    let state = std::sync::Arc::clone(&host.state);
    let settle = |owner: &'static str, deal: DealRecord| {
        let (state, present) = (std::sync::Arc::clone(&state), present.clone());
        tokio::task::spawn_blocking(move || settle_deal(&state, owner, &deal, &present))
    };
    assert!(settle("hero-6", offer).await.unwrap().is_empty());
    host.state
        .engine()
        .expect("the host's owner")
        .chaos(ChaosRequest::Commit {
            fault: CommitFault::Refused,
            count: 1,
        })
        .await
        .expect("scripted");

    let refused = settle("fruit_vendor", accept.clone()).await.unwrap();

    assert!(refused.is_empty());
    assert!(
        host.state
            .deals()
            .between("hero-6", "fruit_vendor")
            .is_some(),
        "a checkpoint the store refused for good moved nothing and consumed no offer"
    );
    let mut moved = Vec::new();
    for _ in 0..80 {
        moved = settle("fruit_vendor", accept.clone()).await.unwrap();
        if !moved.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    assert!(!moved.is_empty(), "the offer is accepted again and settles");
}

/// A raw post, with no operation id added for it.
async fn unkeyed(host: &Running, address: &str, body: Value) -> InventoryReply<Changed> {
    post_json(host.port, address, &body).await.unwrap()
}

#[tokio::test]
async fn a_change_needs_an_operation_and_a_retry_under_it_changes_nothing_twice() {
    let host = host().await;
    seed(&host, "danny", "character", &[("ochre", 5)]).await;
    seed(&host, "stash", "character", &[("rags", 1)]).await;

    let consume = json!({"owner": "danny", "item": "ochre", "count": 2, "why": "sky"});
    assert_eq!(
        refusal(unkeyed(&host, path::INVENTORY_CONSUME, consume.clone()).await),
        InventoryError::OperationRequired
    );
    let keyed = |body: &Value, id: &str| {
        let mut body = body.clone();
        body["operation"] = json!(id);
        body
    };
    let first = done(unkeyed(&host, path::INVENTORY_CONSUME, keyed(&consume, "op-a")).await);
    let again = done(unkeyed(&host, path::INVENTORY_CONSUME, keyed(&consume, "op-a")).await);
    assert_eq!(first.applied, again.applied);
    assert_eq!(held(&host, "danny").await, vec![("ochre".to_owned(), 3)]);

    let other = json!({"owner": "danny", "item": "ochre", "count": 1, "why": "sky"});
    assert_eq!(
        refusal(unkeyed(&host, path::INVENTORY_CONSUME, keyed(&other, "op-a")).await),
        InventoryError::OperationReused
    );

    let transfer = json!({"from": "danny", "to": "stash", "item": "ochre", "count": 1,
        "why": "shared", "operation": "op-t"});
    let _ = done(unkeyed(&host, path::INVENTORY_TRANSFER, transfer.clone()).await);
    let _ = done(unkeyed(&host, path::INVENTORY_TRANSFER, transfer).await);
    assert_eq!(held(&host, "danny").await, vec![("ochre".to_owned(), 2)]);
}

#[tokio::test]
async fn a_set_needs_an_operation_and_a_repeat_never_overwrites_what_changed_since() {
    let host = host().await;
    let seed = json!({"owner": "danny", "kind": "character", "operation": "set-1",
        "items": [json!(item("ochre", 3))]});

    let _ = done(unkeyed(&host, path::INVENTORY_SET, seed.clone()).await);
    let _ = done(
        unkeyed(
            &host,
            path::INVENTORY_CONSUME,
            json!({"owner": "danny", "item": "ochre", "count": 2, "why": "sky",
                "operation": "use-1"}),
        )
        .await,
    );
    // The same set again (a retry whose answer was lost) answers the first and keeps the change.
    let _ = done(unkeyed(&host, path::INVENTORY_SET, seed.clone()).await);
    assert_eq!(held(&host, "danny").await, vec![("ochre".to_owned(), 1)]);

    let mut unnamed = seed;
    unnamed
        .as_object_mut()
        .expect("an object")
        .remove("operation");
    assert_eq!(
        refusal(unkeyed(&host, path::INVENTORY_SET, unnamed).await),
        InventoryError::OperationRequired
    );
}

#[test]
fn crafted_output_exceeding_twice_material_value_is_refused() {
    // 1 torch (1 cp) cannot be crafted into a longsword (1,500 cp = 15 GP): SRD 5.2.1 p. 97 caps
    // crafted output value at 2x consumed raw material value.
    let bag = inventory(
        "danny",
        OwnerKind::Character,
        &[("torch", 2), ("dagger", 1)],
    );
    let things: [String; 0] = [];
    let ctx = GainContext {
        things: &things,
        lying: &[],
        searched: &[],
        known: &[],
        present: &[],
    };
    let exploit = [
        spent("torch", 1),
        InventoryDelta {
            source: Some(GainSource::Made),
            made_from: vec![ItemCount {
                item: "torch".to_owned(),
                count: 1,
            }],
            name: Some("longsword".to_owned()),
            look: Some("a forged steel blade".to_owned()),
            ..delta("longsword", 1, InventoryReason::Gained)
        },
    ];
    let refused = judge_deltas(&bag, &exploit, &ctx);
    assert!(refused.changes.is_empty(), "{:?}", refused.changes);
    assert!(
        refused.refused.iter().any(|err| matches!(
            err,
            InventoryError::CraftValueExceeded {
                item,
                output_cp: 1_500,
                max_cp: 2,
            } if item == "longsword"
        )),
        "{:?}",
        refused.refused
    );

    // Legitimate craft: 1 dagger (200 cp) -> 2 clubs (10 cp each = 20 cp <= 400 cp) succeeds.
    let valid = [
        spent("dagger", 1),
        InventoryDelta {
            source: Some(GainSource::Made),
            made_from: vec![ItemCount {
                item: "dagger".to_owned(),
                count: 1,
            }],
            name: Some("club".to_owned()),
            look: Some("a sturdy wooden club".to_owned()),
            ..delta("club", 2, InventoryReason::Gained)
        },
    ];
    let ok = judge_deltas(&bag, &valid, &ctx);
    assert!(ok.refused.is_empty(), "{:?}", ok.refused);
    assert_eq!(ok.changes.len(), 2);
}

#[tokio::test]
async fn uncatalogued_gathered_items_are_capped_at_ten_and_marked_non_sellable() {
    let bag = inventory("danny", OwnerKind::Character, &[("dry-sticks", 8)]);
    let things: [String; 0] = [];
    let ctx = GainContext {
        things: &things,
        lying: &[],
        searched: &[],
        known: &[],
        present: &[],
    };

    // Gathering 5 more would push total to 13 > 10: refused with GatheredLimitExceeded.
    let too_many = [InventoryDelta {
        name: Some("dry sticks".to_owned()),
        ..gain("dry-sticks", 5, Some(GainSource::Gathered))
    }];
    let refused = judge_deltas(&bag, &too_many, &ctx);
    assert!(refused.changes.is_empty());
    assert_eq!(
        refused.refused,
        [InventoryError::GatheredLimitExceeded {
            item: "dry-sticks".to_owned(),
            count: 13,
            limit: super::inventory::GATHERED_UNCATALOGUED_MAX,
        }]
    );

    // Gathering through the host tags the uncatalogued item non_sellable so pricing it fails.
    let host = host().await;
    seed(&host, "danny", "character", &[("ochre", 1)]).await;
    let gathered = [InventoryDelta {
        name: Some("dry sticks".to_owned()),
        ..gain("dry-sticks", 3, Some(GainSource::Gathered))
    }];
    let applied = take_judged_changes(&host.state, "danny", &gathered, &[]);
    assert_eq!(applied.len(), 1);
    let price_reply: InventoryReply<Priced> = post(
        &host,
        path::INVENTORY_PRICE,
        json!({"owner": "danny", "item": "dry-sticks", "price_cp": 50}),
    )
    .await;
    assert_eq!(
        refusal(price_reply),
        InventoryError::NotSellable {
            item: "dry-sticks".to_owned(),
        }
    );
}

#[tokio::test]
async fn transfer_and_attunement_enforce_srd_weight_and_three_item_limits() {
    use df_rules::srd_equipment_prices::Weight;

    use super::inventory::MAX_ATTUNEMENT_SLOTS;

    // Carrying capacity check on change_own_with_capacity: plate armor weighs 65 lb (65,000 mp).
    // A STR 4 hero can only carry 60 lb (60,000 mp).
    let host = host().await;
    seed(&host, "weak_hero", "character", &[("ochre", 1)]).await;
    let over = super::inventory::change_own_with_capacity(
        &host.state,
        "weak_hero",
        InventoryChange::Add {
            item: "plate-armor".to_owned(),
            count: 1,
            name: Some("Plate Armor".to_owned()),
            look: Some("steel plate".to_owned()),
            usage: Some(ItemUse::Kept),
            price_cp: None,
            why: "found armor".to_owned(),
        },
        Some(Weight::from_milli_pounds(60_000)),
        (None, None),
    );
    assert!(
        matches!(over, Err(InventoryError::OverCapacity { .. })),
        "{over:?}"
    );
    let fits = super::inventory::change_own_with_capacity(
        &host.state,
        "weak_hero",
        InventoryChange::Add {
            item: "plate-armor".to_owned(),
            count: 1,
            name: Some("Plate Armor".to_owned()),
            look: Some("steel plate".to_owned()),
            usage: Some(ItemUse::Kept),
            price_cp: None,
            why: "found armor".to_owned(),
        },
        Some(Weight::from_milli_pounds(150_000)),
        (None, None),
    );
    assert!(fits.is_ok(), "{fits:?}");

    // Attunement 3-item cap + auto-unattune when item count drops to 0 (SRD 5.2.1 p. 221).
    let bag = inventory(
        "wizard",
        OwnerKind::Character,
        &[
            ("ring_1", 1),
            ("ring_2", 1),
            ("cloak_3", 1),
            ("amulet_4", 1),
        ],
    );
    let bag = bag.attune("ring_1").unwrap();
    let bag = bag.attune("ring_2").unwrap();
    let bag = bag.attune("cloak_3").unwrap();
    assert_eq!(bag.attuned.len(), MAX_ATTUNEMENT_SLOTS);
    assert_eq!(
        bag.attune("amulet_4"),
        Err(InventoryError::AttunementLimit {
            owner: "wizard".to_owned(),
            limit: MAX_ATTUNEMENT_SLOTS,
        })
    );
    assert_eq!(
        bag.attune("ring_1"),
        Err(InventoryError::AlreadyAttuned {
            owner: "wizard".to_owned(),
            item: "ring_1".to_owned(),
        })
    );

    // Losing an attuned item automatically breaks its attunement, freeing a slot.
    let (after_loss, _) = apply_changes(&bag, &[consume("ring_1", 1)]).unwrap();
    assert!(!after_loss.attuned.iter().any(|id| id == "ring_1"));
    assert_eq!(after_loss.attuned.len(), 2);
    let after_reattune = after_loss.attune("amulet_4").unwrap();
    assert_eq!(after_reattune.attuned.len(), 3);
}

#[tokio::test]
async fn non_sellable_preserved_across_transfer_drop_pickup_and_blocks_sold_and_zero_input_made() {
    let host = host().await;
    seed(&host, "danny", "character", &[("ochre", 1)]).await;
    seed(&host, "piper", "character", &[("ochre", 1)]).await;

    // 1) Gather uncatalogued item -> non_sellable.
    let gathered = [InventoryDelta {
        name: Some("dry sticks".to_owned()),
        ..gain("dry-sticks", 4, Some(GainSource::Gathered))
    }];
    assert_eq!(
        take_judged_changes(&host.state, "danny", &gathered, &[]).len(),
        1
    );

    // 2) Selling a non_sellable item via judge_deltas is refused with NotSellable.
    let danny_inv = done(owner_view(&host, "danny").await).inventory;
    let ctx = GainContext {
        things: &[],
        lying: &[],
        searched: &[],
        known: &[],
        present: &["piper".to_owned()],
    };
    let sell_attempt = [
        delta("dry-sticks", -1, InventoryReason::Sold),
        InventoryDelta {
            source: Some(GainSource::Exchange),
            paid_with: vec![ItemCount {
                item: "dry-sticks".to_owned(),
                count: 1,
            }],
            name: Some("copper piece".to_owned()),
            look: Some("a dull copper coin".to_owned()),
            ..delta("copper-piece", 10, InventoryReason::Gained)
        },
    ];
    let refused_sale = judge_deltas(&danny_inv, &sell_attempt, &ctx);
    assert!(refused_sale.changes.is_empty());
    assert!(
        refused_sale.refused.contains(&InventoryError::NotSellable {
            item: "dry-sticks".to_owned(),
        }),
        "{:?}",
        refused_sale.refused
    );

    // 3) Transferring a non_sellable item preserves non_sellable on the receiver (no laundering!).
    let _: Changed = done(
        post(
            &host,
            path::INVENTORY_TRANSFER,
            json!({
                "from": "danny",
                "to": "piper",
                "item": "dry-sticks",
                "count": 1,
                "why": "pass"
            }),
        )
        .await,
    );
    let piper_price: InventoryReply<Priced> = post(
        &host,
        path::INVENTORY_PRICE,
        json!({"owner": "piper", "item": "dry-sticks", "price_cp": 50}),
    )
    .await;
    assert_eq!(
        refusal(piper_price),
        InventoryError::NotSellable {
            item: "dry-sticks".to_owned(),
        }
    );

    // 4) Dropping and picking back up preserves non_sellable across ground-<place>.
    let _: Value = post_json(
        host.port,
        "/dev/world/arrive",
        &json!({"place": {"id": "field-launder", "name": "a field",
            "things": [{"id": "old-oak", "name": "the old oak", "look": "a broad oak"}]}}),
    )
    .await
    .unwrap();
    super::inventory::drop_own(&host.state, "danny", "dry-sticks", 1, (None, None))
        .expect("drops dry-sticks on field ground");
    let ground_view = done(owner_view(&host, "ground-field-launder").await);
    assert!(
        ground_view
            .inventory
            .non_sellable
            .contains(&"dry-sticks".to_owned()),
        "ground preserves non_sellable"
    );
    seed(&host, "scout", "character", &[("ochre", 1)]).await;
    let pickup = [InventoryDelta {
        source: Some(GainSource::Found),
        place_thing: Some("dry-sticks".to_owned()),
        name: Some("dry sticks".to_owned()),
        look: Some("a bundle of dry sticks".to_owned()),
        ..delta("dry-sticks", 1, InventoryReason::Gained)
    }];
    assert_eq!(
        take_judged_changes(&host.state, "scout", &pickup, &[]).len(),
        2,
        "picked up from ground"
    );
    let scout_price: InventoryReply<Priced> = post(
        &host,
        path::INVENTORY_PRICE,
        json!({"owner": "scout", "item": "dry-sticks", "price_cp": 50}),
    )
    .await;
    assert_eq!(
        refusal(scout_price),
        InventoryError::NotSellable {
            item: "dry-sticks".to_owned(),
        }
    );

    // 5) Crafting an uncatalogued item from zero-value/non-sellable inputs tags it non_sellable.
    let craft = [
        delta("dry-sticks", -1, InventoryReason::UsedUp),
        InventoryDelta {
            source: Some(GainSource::Made),
            made_from: vec![ItemCount {
                item: "dry-sticks".to_owned(),
                count: 1,
            }],
            name: Some("carved twig idol".to_owned()),
            look: Some("a rough twig figure".to_owned()),
            ..delta("carved-idol", 1, InventoryReason::Gained)
        },
    ];
    assert_eq!(
        take_judged_changes(&host.state, "danny", &craft, &[]).len(),
        2
    );
    let idol_price: InventoryReply<Priced> = post(
        &host,
        path::INVENTORY_PRICE,
        json!({"owner": "danny", "item": "carved-idol", "price_cp": 500}),
    )
    .await;
    assert_eq!(
        refusal(idol_price),
        InventoryError::NotSellable {
            item: "carved-idol".to_owned(),
        }
    );
}

#[tokio::test]
async fn uncached_hero_capacity_is_enforced_after_restart_in_change_own_and_judged_changes() {
    use df_table::creation::{CreationTable, HeroStart};
    use df_table::identity::SeatId;
    use df_table::machine::{CarryItem, Entry};

    use crate::creation::rules::HeroRules;

    let host = host().await;
    let hero_id: u64 = 88;
    let owner = crate::creation::rules::sheet_id(hero_id);
    seed(&host, &owner, "character", &[("ochre", 1)]).await;

    // Persist a STR 8 Medium Wizard (carrying capacity = 8 * 15 = 120 lb) without calling weigh().
    let players_dir = host
        .state
        .playground()
        .files()
        .assets()
        .join(crate::seat::PLAYERS_DIRECTORY);
    std::fs::create_dir_all(&players_dir).expect("players dir");
    let seat = SeatId::new(1);
    let mut creation =
        CreationTable::enter(&Entry::carrying(vec![CarryItem::Seat(seat)])).expect("enter");
    creation
        .begin(
            seat,
            HeroStart {
                hero: hero_id,
                name: "Bram".to_owned(),
                species: "dwarf".to_owned(),
                class: "wizard".to_owned(),
                portrait: None,
                public_story: Vec::new(),
            },
            &HeroRules,
        )
        .expect("begin");
    for (slot, opt) in [
        ("background", "sage"),
        ("background-cantrip-1", "light"),
        ("background-cantrip-2", "mage-hand"),
        ("background-spell", "detect-magic"),
        ("background-casting-ability", "intelligence"),
        ("ability-method", "point-buy"),
        ("strength", "8"),
        ("dexterity", "14"),
        ("constitution", "15"),
        ("intelligence", "15"),
        ("wisdom", "10"),
        ("charisma", "8"),
        ("ability-increase", "one-each"),
        ("class-skill-1", "investigation"),
        ("class-skill-2", "medicine"),
        ("language-1", "dwarvish"),
        ("language-2", "elvish"),
        ("alignment", "neutral-good"),
        ("class-equipment", "a"),
        ("background-equipment", "a"),
        ("cantrip-1", "light"),
        ("cantrip-2", "mage-hand"),
        ("cantrip-3", "prestidigitation"),
        ("spellbook-1", "detect-magic"),
        ("spellbook-2", "comprehend-languages"),
        ("spellbook-3", "identify"),
        ("spellbook-4", "magic-missile"),
        ("spellbook-5", "shield"),
        ("spellbook-6", "sleep"),
        ("prepared-1", "magic-missile"),
        ("prepared-2", "shield"),
        ("prepared-3", "sleep"),
        ("prepared-4", "detect-magic"),
    ] {
        creation
            .choose(seat, slot, opt, &HeroRules)
            .expect("choose");
    }
    let build = creation.build_of(hero_id).expect("built hero");
    HeroRules::sheet(build.hero.as_ref().expect("hero"), &build.draft).expect("legal wizard build");
    std::fs::write(
        players_dir.join("creation.json"),
        serde_json::to_vec(&creation).expect("json"),
    )
    .expect("writes creation.json");

    // 2x plate-armor = 130 lb > 120 lb capacity: change_own refuses OverCapacity without weigh().
    let over = super::inventory::change_own(
        &host.state,
        &owner,
        InventoryChange::Add {
            item: "plate-armor".to_owned(),
            count: 2,
            name: Some("Plate Armor".to_owned()),
            look: Some("heavy plate".to_owned()),
            usage: Some(ItemUse::Kept),
            price_cp: None,
            why: "looted".to_owned(),
        },
        (None, None),
    );
    assert!(
        matches!(over, Err(InventoryError::OverCapacity { .. })),
        "{over:?}"
    );

    // take_judged_changes must also refuse OverCapacity when cache was cold.
    let gifted_heavy = [InventoryDelta {
        source: Some(GainSource::Given),
        giver: Some("smith".to_owned()),
        name: Some("Plate Armor".to_owned()),
        look: Some("heavy plate".to_owned()),
        ..delta("plate-armor", 2, InventoryReason::Gained)
    }];
    let applied = take_judged_changes(&host.state, &owner, &gifted_heavy, &["smith".to_owned()]);
    assert!(applied.is_empty(), "over_capacity must reject judged gain");
}

#[tokio::test]
async fn attune_and_unattune_routes_enforce_three_item_cap() {
    let host = host().await;
    seed(
        &host,
        "wizard",
        "character",
        &[
            ("ring_1", 1),
            ("ring_2", 1),
            ("cloak_3", 1),
            ("amulet_4", 1),
        ],
    )
    .await;

    for (idx, id) in ["ring_1", "ring_2", "cloak_3"].into_iter().enumerate() {
        let view: InventoryView = done(
            post(
                &host,
                path::INVENTORY_ATTUNE,
                json!({"owner": "wizard", "item": id, "operation": format!("attune-{idx}")}),
            )
            .await,
        );
        assert_eq!(view.inventory.attuned.len(), idx + 1);
    }

    // 4th attunement hits the SRD 5.2.1 3-item cap.
    let over: InventoryReply<InventoryView> = post(
        &host,
        path::INVENTORY_ATTUNE,
        json!({"owner": "wizard", "item": "amulet_4", "operation": "attune-over"}),
    )
    .await;
    assert_eq!(
        refusal(over),
        InventoryError::AttunementLimit {
            owner: "wizard".to_owned(),
            limit: super::inventory::MAX_ATTUNEMENT_SLOTS,
        }
    );

    // Duplicate attunement is rejected.
    let dup: InventoryReply<InventoryView> = post(
        &host,
        path::INVENTORY_ATTUNE,
        json!({"owner": "wizard", "item": "ring_1", "operation": "attune-dup"}),
    )
    .await;
    assert_eq!(
        refusal(dup),
        InventoryError::AlreadyAttuned {
            owner: "wizard".to_owned(),
            item: "ring_1".to_owned(),
        }
    );

    // Unattuning frees a slot and allows attuning the 4th item.
    let freed: InventoryView = done(
        post(
            &host,
            path::INVENTORY_UNATTUNE,
            json!({"owner": "wizard", "item": "ring_1", "operation": "unattune-1"}),
        )
        .await,
    );
    assert_eq!(freed.inventory.attuned.len(), 2);

    let not_attuned: InventoryReply<InventoryView> = post(
        &host,
        path::INVENTORY_UNATTUNE,
        json!({"owner": "wizard", "item": "ring_1", "operation": "unattune-again"}),
    )
    .await;
    assert_eq!(
        refusal(not_attuned),
        InventoryError::NotAttuned {
            owner: "wizard".to_owned(),
            item: "ring_1".to_owned(),
        }
    );

    let fourth: InventoryView = done(
        post(
            &host,
            path::INVENTORY_ATTUNE,
            json!({"owner": "wizard", "item": "amulet_4", "operation": "attune-4"}),
        )
        .await,
    );
    assert_eq!(fourth.inventory.attuned.len(), 3);
    assert!(fourth.inventory.attuned.contains(&"amulet_4".to_owned()));
}
