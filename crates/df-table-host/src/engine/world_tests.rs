//! The world document in the owner's checkpoint (F2): a change is answered only once it is
//! durable, a write the store did not take changes nothing for any reader, a trade is whole for
//! every reader while it commits, changes that wait together are one commit, and two planners of
//! the last item see exactly one of them succeed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::commit::{
    CommitOutcome, CommitStore, FsOp, IoKind, MemoryCommitStore, OpenOutcome, ScriptedCommit,
    StoreCause,
};
use super::fixtures::{RigOptions, count_lines, rig, rig_with};
use crate::world::book::{WorldBook, WorldCommitError};
use crate::world::document::{WorldDelta, WorldDocument};
use crate::world::inventory::{Inventory, InventoryItem, ItemUse, OwnerKind};

fn item(id: &str, count: u64) -> InventoryItem {
    InventoryItem {
        id: id.to_owned(),
        name: id.to_owned(),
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

/// The hero with the coins and the shop with the rope: the world before the trade.
fn before_the_trade() -> [Inventory; 2] {
    [
        inventory("hero", OwnerKind::Character, &[("coin", 10), ("rope", 0)]),
        inventory("shop", OwnerKind::Shop, &[("coin", 0), ("rope", 1)]),
    ]
}

/// The hero has the rope and the shop a coin of it: the world after the trade.
fn after_the_trade() -> [Inventory; 2] {
    [
        inventory("hero", OwnerKind::Character, &[("coin", 9), ("rope", 1)]),
        inventory("shop", OwnerKind::Shop, &[("coin", 1), ("rope", 0)]),
    ]
}

/// A change of both sides, planned from what `book` holds now.
fn change_to(book: &WorldBook, put: [Inventory; 2]) -> WorldDelta {
    let snapshot = book.snapshot();
    let expect = ["hero", "shop"]
        .iter()
        .map(|owner| {
            (
                (*owner).to_owned(),
                snapshot.inventories.get(*owner).cloned(),
            )
        })
        .collect();
    WorldDelta::inventories(expect, put.to_vec())
}

fn io() -> StoreCause {
    StoreCause::Io {
        kind: IoKind::Other,
        op: FsOp::Rename,
    }
}

/// Commits `delta` from a thread that may block, as a route's blocking task does.
async fn committed(book: &WorldBook, delta: WorldDelta) -> Result<(), WorldCommitError> {
    let book = book.clone();
    tokio::task::spawn_blocking(move || book.commit(delta))
        .await
        .expect("the task ran")
}

#[tokio::test]
async fn a_change_is_answered_once_durable_and_a_refused_write_changes_nothing_for_any_reader() {
    let rig = rig_with(RigOptions {
        script: vec![ScriptedCommit::Outcome(CommitOutcome::NotCommitted {
            cause: io(),
        })],
        ..RigOptions::default()
    });
    let book = rig.handle.world().clone();
    let first = change_to(&book, before_the_trade());

    let refused = committed(&book, first.clone()).await;

    assert_eq!(refused, Err(WorldCommitError::NotCommitted));
    assert_eq!(
        *book.snapshot(),
        WorldDocument::default(),
        "a write the store did not take is no change"
    );
    assert!(rig.store.records().is_empty());
    assert_eq!(count_lines(&rig.log, "COMMIT failed"), 1);

    // The owner backs off from a failed write, as it does for an input.
    assert_eq!(
        committed(&book, first.clone()).await,
        Err(WorldCommitError::Busy)
    );
    rig.clock.advance_ms(60_000);
    committed(&book, first).await.expect("taken");

    let world = book.snapshot();
    assert_eq!(world.inventories["hero"].items[0].count, 10);
    assert_eq!(world.inventories["shop"].items[1].count, 1);
    let records = rig.store.records();
    assert_eq!(records.len(), 1, "one checkpoint holds both sides");
    assert_eq!(count_lines(&rig.log, "COMMIT applied"), 1);
}

#[tokio::test]
async fn a_trade_is_whole_for_every_reader_while_it_commits() {
    let rig = rig();
    let book = rig.handle.world().clone();
    committed(&book, change_to(&book, before_the_trade()))
        .await
        .expect("stocked");
    let done = Arc::new(AtomicBool::new(false));
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let (book, done) = (book.clone(), Arc::clone(&done));
            std::thread::spawn(move || {
                let mut seen = 0_u32;
                while !done.load(Ordering::Acquire) {
                    let world = book.snapshot();
                    let hero = &world.inventories["hero"];
                    let shop = &world.inventories["shop"];
                    let state = (
                        hero.items[0].count,
                        hero.items[1].count,
                        shop.items[0].count,
                        shop.items[1].count,
                    );
                    assert!(
                        state == (10, 0, 0, 1) || state == (9, 1, 1, 0),
                        "a reader saw half a trade: {state:?}"
                    );
                    seen += 1;
                }
                seen
            })
        })
        .collect();

    for round in 0..40 {
        let put = if round % 2 == 0 {
            after_the_trade()
        } else {
            before_the_trade()
        };
        committed(&book, change_to(&book, put))
            .await
            .expect("the trade commits");
    }

    done.store(true, Ordering::Release);
    for reader in readers {
        assert!(reader.join().expect("the reader held") > 0);
    }
}

#[tokio::test]
async fn two_planners_of_the_last_item_see_exactly_one_of_them_succeed() {
    let rig = rig();
    let book = rig.handle.world().clone();
    committed(&book, change_to(&book, before_the_trade()))
        .await
        .expect("stocked");
    // Both seats plan their purchase from the same snapshot: the shop has one rope.
    let first = change_to(&book, after_the_trade());
    let second = change_to(&book, after_the_trade());

    let (one, two) = (
        committed(&book, first).await,
        committed(&book, second).await,
    );

    assert_eq!(one, Ok(()));
    assert!(
        matches!(two, Err(WorldCommitError::Conflict { .. })),
        "the second planned from a snapshot the first replaced: {two:?}"
    );
    let world = book.snapshot();
    assert_eq!(world.inventories["shop"].items[1].count, 0);
    assert_eq!(world.inventories["hero"].items[1].count, 1);
}

#[tokio::test]
async fn changes_that_wait_together_are_one_commit_and_each_is_answered_after_it() {
    let rig = rig_with(RigOptions {
        script: vec![ScriptedCommit::Blocks],
        ..RigOptions::default()
    });
    let book = rig.handle.world().clone();
    // The first change holds the write; the rest queue behind it.
    let held = tokio::spawn({
        let book = book.clone();
        async move { committed(&book, WorldDelta::name("Mara")).await }
    });
    while rig.store.attempts() < 1 {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let waiting: Vec<_> = (0..17)
        .map(|number| {
            let book = book.clone();
            tokio::spawn(async move {
                committed(&book, WorldDelta::name(&format!("Name {number}"))).await
            })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        book.snapshot().names.is_empty(),
        "nothing is published before its write ends"
    );

    rig.store.release();

    assert_eq!(held.await.expect("joined"), Ok(()));
    for change in waiting {
        assert_eq!(change.await.expect("joined"), Ok(()));
    }
    assert_eq!(book.snapshot().names.len(), 18);
    assert_eq!(
        rig.store.attempts(),
        2,
        "the first write, then one for the seventeen that waited"
    );
}

#[tokio::test]
async fn a_change_that_leaves_the_world_as_it_is_needs_no_commit() {
    let rig = rig();
    let book = rig.handle.world().clone();
    committed(&book, WorldDelta::name("Mara"))
        .await
        .expect("given");
    let attempts = rig.store.attempts();

    committed(&book, WorldDelta::name("Mara"))
        .await
        .expect("given again");

    assert_eq!(rig.store.attempts(), attempts);
}

#[tokio::test]
async fn the_world_a_commit_wrote_is_what_the_next_open_of_the_store_reads() {
    let disk = super::commit::MemoryDisk::default();
    let store = super::fixtures::open(Box::new(MemoryCommitStore::new(disk.clone())));
    let clock = Arc::new(df_table::testkit::ManualClock::default());
    let log = Arc::new(crate::event_log::EventLog::default());
    let handle = super::EngineHandle::start(
        super::fixtures::config(&RigOptions::default()),
        super::fixtures::adapters(clock, &log),
        store,
        Arc::clone(&log),
    )
    .expect("the owner starts");
    let book = handle.world().clone();
    committed(&book, change_to(&book, after_the_trade()))
        .await
        .expect("committed");
    committed(&book, WorldDelta::name("Mara"))
        .await
        .expect("committed");
    let expected = (*book.snapshot()).clone();
    assert_eq!(
        handle.stop(Duration::from_secs(10)).await,
        super::handle::Stopped::Clean
    );

    let mut reopened = MemoryCommitStore::new(disk);
    let OpenOutcome::At(head) = reopened.open().expect("the store reopens").outcome else {
        panic!("the store holds a head");
    };

    assert_eq!(
        WorldDocument::from_segments(&head.segments),
        Ok(expected),
        "the head's world segments are the world that was published"
    );
}

#[tokio::test]
async fn a_book_no_owner_has_taken_refuses_every_change_and_never_answers_ok() {
    let book = WorldBook::new();

    let refused = committed(&book, WorldDelta::name("Mara")).await;

    assert_eq!(refused, Err(WorldCommitError::Unavailable));
    assert_eq!(*book.snapshot(), WorldDocument::default());
}

#[tokio::test]
async fn a_change_made_for_a_seat_that_is_held_revoked_or_paused_before_the_commit_is_withheld() {
    use df_table::identity::SeatId;

    use super::fence::{FenceUpdate, HoldKey};
    let rig = rig();
    let book = rig.handle.world().clone();
    let seat = SeatId::new(1);

    // A hold that lands after the claim was made refuses the change where it is committed.
    let claim = rig.handle.seat_claim(1).await.expect("a claim");
    let claimed = book.claimed(claim.clone());
    rig.handle
        .fence(FenceUpdate::Hold {
            hold: HoldKey::SeatHeld { seat },
        })
        .await
        .expect("held");
    assert_eq!(
        committed(&claimed, WorldDelta::name("Mara")).await,
        Err(WorldCommitError::Withheld)
    );
    assert!(book.snapshot().names.is_empty(), "nothing was changed");
    // The seat held already has no claim to make.
    assert!(rig.handle.seat_claim(1).await.is_err());
    rig.handle
        .fence(FenceUpdate::Clear {
            hold: HoldKey::SeatHeld { seat },
        })
        .await
        .expect("cleared");
    committed(&claimed, WorldDelta::name("Mara"))
        .await
        .expect("a hold that cleared before the commit does not refuse it");

    // A revocation raises the seat's membership: the claim of the old membership no longer holds.
    let claim = rig.handle.seat_claim(1).await.expect("a claim");
    rig.handle
        .fence(FenceUpdate::Revoke { seat })
        .await
        .expect("revoked");
    assert_eq!(
        committed(&book.claimed(claim), WorldDelta::name("Aldric")).await,
        Err(WorldCommitError::Withheld)
    );

    // A pause that lands first refuses the change of a seat that is not held.
    let other = rig.handle.seat_claim(2).await.expect("a claim");
    rig.handle
        .fence(FenceUpdate::Hold {
            hold: HoldKey::Paused,
        })
        .await
        .expect("paused");
    assert_eq!(
        committed(&book.claimed(other), WorldDelta::name("Rowan")).await,
        Err(WorldCommitError::Withheld)
    );
    assert_eq!(
        book.snapshot().names.len(),
        1,
        "only the first name was kept"
    );
}

#[tokio::test]
async fn a_commit_whose_answer_was_lost_is_unconfirmed_and_the_same_operation_resolves_it() {
    use crate::world::document::{OperationKey, Replay};
    let rig = rig_with(RigOptions {
        script: vec![ScriptedCommit::Lands],
        ..RigOptions::default()
    });
    let book = rig.handle.world().clone();
    let key = OperationKey::new("op-1", "name", &"http", &"Mara").expect("a key");
    let delta =
        WorldDelta::name("Mara").then(WorldDelta::operation(&key, serde_json::json!("done")));

    // The head moved and the answer never came: the owner ends, and the change is not "refused".
    let answered = committed(&book, delta).await;

    assert_eq!(answered, Err(WorldCommitError::Unconfirmed));
    assert_eq!(
        WorldCommitError::Unconfirmed.status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );
    // The owner has ended (and let go of the store) when `stop` answers: nothing is waited for by
    // the clock.
    let stopped = rig.handle.stop(Duration::from_secs(10)).await;
    assert!(
        matches!(stopped, crate::engine::handle::Stopped::Faulted(_)),
        "the owner ended on the lost answer: {stopped:?}"
    );
    let store = Arc::clone(&rig.store);
    drop(rig);
    let restarted =
        super::fixtures::story_rig_on(store).expect("the store opens over the head that moved");

    let world = restarted.handle.world().snapshot();
    assert!(world.names.contains("Mara"), "the change was in the head");
    assert!(
        matches!(world.replay(&key), Replay::Done(_)),
        "the same operation id is answered from the first, not applied again"
    );
    let other = OperationKey::new("op-1", "name", &"http", &"Aldric").expect("a key");
    assert!(
        matches!(world.replay(&other), Replay::Reused),
        "the same id for another request is never the old answer"
    );
}

#[test]
fn a_receipt_the_window_dropped_is_expired_never_new_and_the_counter_stops_below_the_ceiling() {
    use crate::world::document::{
        MAXIMUM_OPERATIONS, OperationKey, Replay, WorldDelta, WorldDocument, WorldRefusal,
    };
    let mut world = WorldDocument::default();
    let key = |id: &str| OperationKey::new(id, "name", &"http", &id).expect("a key");
    for number in 0..=MAXIMUM_OPERATIONS {
        let key = key(&format!("op-{number}"));
        world
            .apply(&WorldDelta::operation(&key, serde_json::json!(number)))
            .expect("applied");
    }

    // The oldest was dropped from the window: a repeat of it is expired, and cannot be applied.
    assert!(matches!(world.replay(&key("op-0")), Replay::Expired));
    assert!(matches!(world.replay(&key("op-1")), Replay::Done(_)));
    assert!(matches!(world.replay(&key("fresh")), Replay::New));
    let again = key("op-0");
    assert!(
        world
            .apply(&WorldDelta::operation(&again, serde_json::json!(0)))
            .is_err(),
        "an expired key is never recorded again"
    );
    // The forgotten ids survive the checkpoint and a restart.
    let mut segments = crate::engine::commit::Segments::default();
    for (name, bytes) in world.segments().expect("segments") {
        segments.insert(name, bytes.to_vec());
    }
    let reread = WorldDocument::from_segments(&segments).expect("read back");
    assert!(matches!(reread.replay(&key("op-0")), Replay::Expired));

    // The writer never emits the place the decoder refuses: with the newest receipt one below the
    // ceiling, the next is a full part, and the head stays one the decoder reads.
    let mut edge = WorldDocument::default();
    std::sync::Arc::make_mut(&mut edge.operations).insert(
        "near".to_owned(),
        crate::world::document::AppliedOperation {
            seq: u64::MAX - 1,
            request: String::new(),
            order: None,
            result: serde_json::json!(0),
        },
    );
    let last = key("last");
    let refused = edge.apply(&WorldDelta::operation(&last, serde_json::json!(0)));
    assert_eq!(
        refused,
        Err(WorldRefusal::Full {
            part: crate::world::document::WorldPart::Operations
        })
    );
}

#[test]
fn a_key_older_than_everything_the_world_forgot_is_expired_whether_or_not_its_digest_is_kept() {
    use crate::world::document::{
        MAXIMUM_OPERATIONS, OperationKey, Replay, WorldDelta, WorldDocument,
    };
    let ordered = |id: &str, order: u64| {
        OperationKey::new(id, "pay", &"http", &id)
            .expect("a key")
            .ordered(order)
    };
    let mut world = WorldDocument::default();
    for number in 0..=MAXIMUM_OPERATIONS as u64 {
        let key = ordered(&format!("seat-1-said-{number}"), number + 10);
        world
            .apply(&WorldDelta::operation(&key, serde_json::json!(number)))
            .expect("applied");
    }
    // The first receipt left the window, and the low-water mark stands at its order.
    assert_eq!(world.evicted_through, 10);

    // A key never seen, issued before it, can never run: no receipt and no digest need exist.
    assert!(matches!(
        world.replay(&ordered("seat-2-said-1", 5)),
        Replay::Expired
    ));
    assert!(matches!(
        world.replay(&ordered("seat-2-said-2", 10)),
        Replay::Expired
    ));
    let older = ordered("seat-2-said-3", 9);
    assert!(
        world
            .apply(&WorldDelta::operation(&older, serde_json::json!(0)))
            .is_err(),
        "an old key is not recorded either"
    );
    // A key issued after it is new, and a key in the window still answers its receipt.
    assert!(matches!(
        world.replay(&ordered("seat-2-said-4", 11)),
        Replay::New
    ));
    assert!(matches!(
        world.replay(&ordered("seat-1-said-5", 15)),
        Replay::Done(_)
    ));
}
