//! The cost gate of F2 (A1): with the campaign's world in every checkpoint, eighteen inputs at
//! once and eighteen world changes at once each commit within the budget on the real file store,
//! and what the head holds after the host stops is every change that was answered.
//!
//! The world is populated the way a long campaign leaves it: forty inventories, ten memory books
//! of a hundred memories, thirty persona states and fifty names. The fsync is the cost being
//! measured, so the gate runs on Linux; other targets keep the test compiled and ignored.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::engine::commit::{CommitStore, FileCommitStore, OpenOutcome, RealFs};
use crate::engine::committer::OpenedStore;
use crate::engine::handle::Stopped;
use crate::world::book::WorldBook;
use crate::world::document::{WorldDelta, WorldDocument};
use crate::world::inventory::{Inventory, InventoryItem, ItemUse, OwnerKind};
use crate::world::memory::MemoryBook;

use super::real::{start_over_world, tap};

/// The seats of the gate, all joining at once, and the world changes sent at once.
const AT_ONCE: u64 = 18;
/// The budget of S1's decision: the slowest tenth of inputs, from input to reply.
const BUDGET: Duration = Duration::from_millis(400);

fn populated() -> WorldDocument {
    let mut world = WorldDocument::default();
    for number in 0..40 {
        let owner = format!("npc-{number:02}");
        let items = (0..12)
            .map(|item| InventoryItem {
                id: format!("ware-{item}"),
                name: format!("ware {item}"),
                look: "a ware as it looks, in enough words to be a reference sheet".to_owned(),
                usage: ItemUse::Consumed,
                count: 3,
                price_cp: Some(40),
                coin: None,
            })
            .collect();
        let inventory = Inventory::new(&owner, OwnerKind::Shop, items).expect("an inventory");
        world
            .apply(&WorldDelta::inventories(
                vec![(owner.clone(), None)],
                vec![inventory],
            ))
            .expect("stocked");
    }
    for number in 0..10 {
        let owner = format!("mem-{number:02}");
        let memories: Vec<_> = (1..=100)
            .map(|seq| {
                json!({
                    "id": format!("m{seq}"), "owner": owner, "kind": "scene",
                    "title": format!("{owner} {seq}"),
                    "description": "how it looked, in a sentence or two of the scene",
                    "seq": seq, "pictures": ["a.png"]
                })
            })
            .collect();
        let book: MemoryBook = serde_json::from_value(json!({
            "schema": 1, "owner": owner, "next_seq": 101, "galleries": 0, "memories": memories
        }))
        .expect("a book");
        world
            .apply(&WorldDelta::memory(&owner, None, book))
            .expect("kept");
    }
    for number in 0..30 {
        let id = format!("person-{number:02}");
        let state = df_content::persona::PersonaState {
            id: id.clone(),
            turn: 12,
            ..df_content::persona::PersonaState::default()
        };
        world
            .apply(&WorldDelta::persona(&id, None, Some(state)))
            .expect("kept");
    }
    for number in 0..50 {
        world
            .apply(&WorldDelta::name(&format!("Name {number:02}")))
            .expect("given");
    }
    world
}

fn p95(mut elapsed: Vec<Duration>) -> Duration {
    elapsed.sort();
    elapsed[(elapsed.len() * 95).div_ceil(100) - 1]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the cost gate measures fsync on the Linux target"
)]
async fn eighteen_inputs_and_world_changes_at_once_commit_within_the_budget_on_a_big_world() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let root = directory.path().join("campaign").join("store");
    let book = WorldBook::holding(populated());
    let store = OpenedStore::open(
        Box::new(FileCommitStore::new(RealFs, root.clone())),
        Duration::from_secs(10),
    )
    .expect("the store opens");
    let handle =
        Arc::new(start_over_world(store, AT_ONCE, book.clone()).expect("the engine starts"));

    let barrier = Arc::new(tokio::sync::Barrier::new(AT_ONCE as usize));
    let mut inputs = Vec::new();
    for seat in 1..=AT_ONCE {
        let (handle, barrier) = (Arc::clone(&handle), Arc::clone(&barrier));
        inputs.push(tokio::spawn(async move {
            barrier.wait().await;
            let started = Instant::now();
            handle.submit(tap(seat, "join")).await.expect("answered");
            started.elapsed()
        }));
    }
    let mut input_times = Vec::new();
    for task in inputs {
        input_times.push(task.await.expect("joined"));
    }

    let barrier = Arc::new(tokio::sync::Barrier::new(AT_ONCE as usize));
    let mut changes = Vec::new();
    for number in 0..AT_ONCE {
        let (book, barrier) = (book.clone(), Arc::clone(&barrier));
        changes.push(tokio::spawn(async move {
            barrier.wait().await;
            tokio::task::spawn_blocking(move || {
                let started = Instant::now();
                book.commit(WorldDelta::name(&format!("Gate name {number:02}")))
                    .expect("committed");
                started.elapsed()
            })
            .await
            .expect("ran")
        }));
    }
    let mut change_times = Vec::new();
    for task in changes {
        change_times.push(task.await.expect("joined"));
    }
    let (input_p95, change_p95) = (p95(input_times), p95(change_times));
    println!("F2 gate: inputs p95 {input_p95:?}, world changes p95 {change_p95:?}");
    assert!(
        input_p95 <= BUDGET,
        "p95 input-to-reply {input_p95:?} is over {BUDGET:?}"
    );
    assert!(
        change_p95 <= BUDGET,
        "p95 world change {change_p95:?} is over {BUDGET:?}"
    );

    let published = (*book.snapshot()).clone();
    assert_eq!(handle.stop(Duration::from_secs(10)).await, Stopped::Clean);
    let mut reopened = FileCommitStore::new(RealFs, root);
    let OpenOutcome::At(head) = reopened.open().expect("the store reopens").outcome else {
        panic!("a head");
    };
    assert_eq!(
        WorldDocument::from_segments(&head.segments),
        Ok(published),
        "the head holds the world that was published"
    );
}
