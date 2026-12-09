//! The world document in a checkpoint under crash injection (F2): a trade is whole or absent for
//! every reader of the store, at every operation a commit makes, as a process crash and as a power
//! loss; and a campaign's store holds its own names, persona states and memories and no other's
//! (#1938).

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use df_content::persona::PersonaState;

use super::conformance_tests::payload;
use super::sim_fs::SimFs;
use super::{
    Checkpoint, CommitId, CommitOutcome, CommitStore, FileCommitStore, OpenOutcome, Parent,
    Segments,
};
use crate::world::document::{WorldDelta, WorldDocument};
use crate::world::inventory::{Inventory, InventoryItem, ItemUse, OwnerKind};

const WAIT: Duration = Duration::from_secs(1);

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

/// The world with the hero's coins and the shop's last rope.
fn before_the_trade() -> WorldDocument {
    let mut world = WorldDocument::default();
    world
        .apply(&WorldDelta::inventories(
            vec![("hero".to_owned(), None), ("shop".to_owned(), None)],
            vec![
                inventory("hero", OwnerKind::Character, &[("coin", 10), ("rope", 0)]),
                inventory("shop", OwnerKind::Shop, &[("coin", 0), ("rope", 1)]),
            ],
        ))
        .expect("stocked");
    world
}

/// The same world after the hero bought the rope: both sides changed.
fn after_the_trade(before: &WorldDocument) -> WorldDocument {
    let mut world = before.clone();
    world
        .apply(&WorldDelta::inventories(
            vec![
                ("hero".to_owned(), before.inventories.get("hero").cloned()),
                ("shop".to_owned(), before.inventories.get("shop").cloned()),
            ],
            vec![
                inventory("hero", OwnerKind::Character, &[("coin", 9), ("rope", 1)]),
                inventory("shop", OwnerKind::Shop, &[("coin", 1), ("rope", 0)]),
            ],
        ))
        .expect("traded");
    world
}

fn checkpoint(commit: u64, world: &WorldDocument) -> Checkpoint {
    let mut segments = Segments::engine(payload(commit));
    for (name, bytes) in world.segments().expect("the world encodes") {
        segments.insert(name, bytes.to_vec());
    }
    Checkpoint::new(CommitId::new(commit), 1, segments)
}

fn store_on(fs: &SimFs, root: &str) -> FileCommitStore<SimFs> {
    FileCommitStore::new(fs.clone(), root)
}

/// What a scenario was told before it was cut short.
#[derive(Debug, Clone, Copy, Default)]
struct Acknowledged {
    /// The newest commit answered `Committed`.
    commit: u64,
    /// The commit in flight had renamed its head (it answered `Indeterminate` at the sync).
    renamed: bool,
}

/// Opens, commits the world before the trade and then after it, and stops wherever the filesystem
/// was told to crash.
fn run(fs: &SimFs, worlds: &[WorldDocument]) -> Acknowledged {
    let mut seen = Acknowledged::default();
    let mut store = store_on(fs, "var/df");
    let Ok(opened) = store.open() else {
        return seen;
    };
    let mut parent = opened.parent();
    for (index, world) in worlds.iter().enumerate() {
        let commit = index as u64 + 1;
        match store.commit(
            &checkpoint(commit, world),
            parent,
            &AtomicBool::new(false),
            WAIT,
        ) {
            CommitOutcome::Committed {
                generation,
                manifest,
            } => {
                seen.commit = commit;
                parent = Parent::At {
                    generation,
                    manifest,
                };
            }
            CommitOutcome::Indeterminate { step, .. } => {
                seen.renamed = step == super::CommitStep::SyncHead;
                return seen;
            }
            _ => return seen,
        }
    }
    seen
}

/// The world a reader of the reopened store sees: the empty world before any head, else the
/// head's.
fn world_after(fs: &SimFs, what: &str) -> (u64, WorldDocument) {
    let mut store = store_on(fs, "var/df");
    let opened = store
        .open()
        .unwrap_or_else(|error| panic!("{what}: the store must open, not {error:?}"));
    match opened.outcome {
        OpenOutcome::Empty => (0, WorldDocument::default()),
        OpenOutcome::At(head) => (
            head.commit.get(),
            WorldDocument::from_segments(&head.segments)
                .unwrap_or_else(|error| panic!("{what}: the world must decode, not {error}")),
        ),
    }
}

fn assert_whole(
    fs: &SimFs,
    worlds: &[WorldDocument],
    seen: Acknowledged,
    power_loss: bool,
    what: &str,
) {
    let (commit, world) = world_after(fs, what);
    // The world a reader sees is the world of the head's commit, whole: the empty world, the
    // stocked one or the traded one, never a mixture of them.
    let expected = match commit {
        0 => WorldDocument::default(),
        number => worlds[number as usize - 1].clone(),
    };
    assert_eq!(
        world, expected,
        "{what}: the world is that of commit {commit}, whole"
    );
    let newest = seen.commit + u64::from(seen.renamed);
    let oldest = if power_loss { seen.commit } else { newest };
    assert!(
        (oldest..=newest).contains(&commit),
        "{what}: commit {commit} is not {oldest}..={newest} ({seen:?})"
    );
}

#[test]
fn a_trade_is_whole_or_absent_at_every_operation_of_its_commit_and_every_power_loss() {
    let stocked = before_the_trade();
    let traded = after_the_trade(&stocked);
    let worlds = [stocked, traded];

    let dry = SimFs::default();
    assert_eq!(run(&dry, &worlds).commit, 2);
    let total = dry.operations();
    for crash in 1..=total + 1 {
        let fs = SimFs::default();
        fs.crash_at(crash);
        let seen = run(&fs, &worlds);
        assert_whole(
            &fs.crash(),
            &worlds,
            seen,
            false,
            &format!("process crash at operation {crash}"),
        );
        for (index, variant) in fs.power_loss_variants(4_096).into_iter().enumerate() {
            assert_whole(
                &variant,
                &worlds,
                seen,
                true,
                &format!("power loss at operation {crash}, variant {index}"),
            );
        }
    }
}

#[test]
fn a_commit_that_changed_one_part_of_the_world_writes_that_segment_and_the_rest_are_the_same_files()
{
    let stocked = before_the_trade();
    let mut named = stocked.clone();
    named.apply(&WorldDelta::name("Mara")).expect("given");
    let fs = SimFs::default();
    run(&fs, &[stocked.clone(), named.clone()]);
    let mut store = store_on(&fs, "var/df");
    let OpenOutcome::At(head) = store.open().expect("opens").outcome else {
        panic!("a head");
    };

    let first = stocked.segments().expect("encodes");
    let second = named.segments().expect("encodes");
    let changed: Vec<&str> = first
        .iter()
        .zip(&second)
        .filter(|(before, after)| *before.1 != *after.1)
        .map(|(before, _)| before.0)
        .collect();

    assert_eq!(changed, ["world_names"], "only the names segment changed");
    assert_eq!(
        WorldDocument::from_segments(&head.segments),
        Ok(named),
        "the head holds the named world"
    );
}

/// Two campaigns of one data root, each with its own store directory.
#[test]
fn two_campaigns_on_one_data_root_share_no_name_persona_state_or_memory() {
    let fs = SimFs::default();
    let mut tomb = WorldDocument::default();
    tomb.apply(&WorldDelta::name("Mara")).expect("given");
    tomb.apply(&WorldDelta::persona(
        "innkeeper",
        None,
        Some(PersonaState {
            id: "innkeeper".to_owned(),
            turn: 4,
            ..PersonaState::default()
        }),
    ))
    .expect("kept");
    tomb.apply(&WorldDelta::memory(
        "danny",
        None,
        crate::world::memory::MemoryBook::new("danny").expect("a book"),
    ))
    .expect("kept");
    let mut market = WorldDocument::default();
    market.apply(&WorldDelta::name("Aldric")).expect("given");

    for (root, world) in [
        ("var/data/tomb/store", &tomb),
        ("var/data/market/store", &market),
    ] {
        let mut store = store_on(&fs, root);
        let parent = store.open().expect("opens").parent();
        assert!(matches!(
            store.commit(&checkpoint(1, world), parent, &AtomicBool::new(false), WAIT),
            CommitOutcome::Committed { .. }
        ));
    }

    let read = |root: &str| {
        let OpenOutcome::At(head) = store_on(&fs, root).open().expect("opens").outcome else {
            panic!("a head");
        };
        WorldDocument::from_segments(&head.segments).expect("decodes")
    };
    let (tomb_read, market_read) = (read("var/data/tomb/store"), read("var/data/market/store"));
    assert_eq!(tomb_read, tomb);
    assert_eq!(market_read, market);
    assert!(market_read.personas.is_empty() && market_read.memory.is_empty());
    assert!(!market_read.names.contains("Mara") && !tomb_read.names.contains("Aldric"));
}
