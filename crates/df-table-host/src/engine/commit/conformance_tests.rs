//! The conformance suite of the commit store and the crash proof of the file store.
//!
//! One scenario list runs over every store: the memory store, the scripted store, the file store
//! over memory, over the real disk and over `SimFs`. The `SimFs` tests then stop a commit between
//! any two operations, crash the process or lose power (every combination of the unsynced
//! renames, creates and removes), reopen, and check the invariant: the head is the old one or,
//! from the rename, the new one, complete and never `Corrupt`. Payloads are the smallest engine
//! payload the store accepts, so the suite needs no table.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use df_table::effects::TableState;
use df_table::identity::TableId;
use df_table::pipeline::PipelineTable;

use super::encode_engine;
use super::file::FileCommitStore;
use super::format::{
    FORMAT, HeadFile, ManifestFile, ParentRef, PinEntry, PinsFile, decode_manifest, encode,
};
use super::fs::{FsOp, IoKind, MemFs, RealFs, StoreFs};
use super::sim_fs::SimFs;
use super::{
    Checkpoint, CheckpointError, CommitId, CommitOutcome, CommitStep, CommitStore, CorruptCause,
    Digest, MemoryCommitStore, MemoryDisk, OpenOutcome, Parent, PinCause, PinOutcome, RestoreError,
    ScriptControl, ScriptedCommitStore, Segments, StoreCause, SweepOutcome,
};
use crate::engine::limits::{MAXIMUM_PINS, MAXIMUM_RETAINED_HEADS};
use crate::engine::report::{CheckpointDocument, EngineDump};

const ROOT: &str = "var/df";

/// A whole engine payload of commit `commit`: a real `CheckpointDocument` of an empty table.
pub(crate) fn payload(commit: u64) -> Vec<u8> {
    let facts = TableState::new(6).expect("a table state");
    let record = PipelineTable::new(TableId::new(1), facts).to_record(0);
    let dump: EngineDump = serde_json::from_value(serde_json::json!({
        "revision": commit,
        "commit": commit,
        "machine": "lobby",
        "state": "gathering",
        "schema_version": 1,
        "slot": {},
        "table": {
            "seat_capacity": 6,
            "seats": [],
            "active_scene": null,
            "active_beat": null,
            "last_hand_off": null,
            "scenes": [],
            "cast": 0,
            "world_time_s": 0,
            "status": "open",
            "digest": "0000000000000000",
        },
    }))
    .expect("a dump");
    encode_engine(CommitId::new(commit), &CheckpointDocument { dump, record }).expect("a payload")
}

fn checkpoint(commit: u64) -> Checkpoint {
    Checkpoint::new(CommitId::new(commit), 1, Segments::engine(payload(commit)))
}

fn with_extra(commit: u64, extra: &[u8]) -> Checkpoint {
    let mut segments = Segments::engine(payload(commit));
    segments.insert("extra", extra.to_vec());
    Checkpoint::new(CommitId::new(commit), 1, segments)
}

fn calm() -> AtomicBool {
    AtomicBool::new(false)
}

const WAIT: Duration = Duration::from_secs(1);

/// Commits `checkpoint` on top of `parent`, returning the new parent.
fn commit_on(store: &mut dyn CommitStore, parent: Parent, checkpoint: &Checkpoint) -> Parent {
    match store.commit(checkpoint, parent, &calm(), WAIT) {
        CommitOutcome::Committed {
            generation,
            manifest,
        } => Parent::At {
            generation,
            manifest,
        },
        other => panic!("expected a commit, got {other:?}"),
    }
}

/// Commits checkpoints 1 to `count` in a row from an empty store.
fn commit_many(store: &mut dyn CommitStore, count: u64) -> Parent {
    let mut parent = store.open().expect("opens").parent();
    for commit in 1..=count {
        parent = commit_on(store, parent, &checkpoint(commit));
    }
    parent
}

fn engine_of(head: &super::Head) -> Vec<u8> {
    head.segments
        .get("engine")
        .expect("an engine segment")
        .to_vec()
}

/// Where a test's stores keep their files, so each can be opened again over the same files.
trait Backing {
    fn store(&self) -> Box<dyn CommitStore>;
}

struct OnMemFs(MemFs);
impl Backing for OnMemFs {
    fn store(&self) -> Box<dyn CommitStore> {
        Box::new(FileCommitStore::new(self.0.clone(), ROOT))
    }
}

struct OnSimFs(SimFs);
impl Backing for OnSimFs {
    fn store(&self) -> Box<dyn CommitStore> {
        Box::new(FileCommitStore::new(self.0.clone(), ROOT))
    }
}

struct OnDisk(tempfile::TempDir);
impl Backing for OnDisk {
    fn store(&self) -> Box<dyn CommitStore> {
        Box::new(FileCommitStore::new(RealFs, self.0.path().join(ROOT)))
    }
}

struct OnMemoryDisk(MemoryDisk);
impl Backing for OnMemoryDisk {
    fn store(&self) -> Box<dyn CommitStore> {
        Box::new(MemoryCommitStore::new(self.0.clone()))
    }
}

struct OnScript(Arc<ScriptControl>);
impl Backing for OnScript {
    fn store(&self) -> Box<dyn CommitStore> {
        Box::new(ScriptedCommitStore::new(Arc::clone(&self.0)))
    }
}

fn open_empty(backing: &dyn Backing) {
    let mut store = backing.store();
    let opened = store.open().expect("opens");
    assert_eq!(opened.outcome, OpenOutcome::Empty);
    assert_eq!(opened.parent(), Parent::Empty);
    assert!(matches!(opened.sweep, SweepOutcome::Swept(_)));
}

fn first_commit_is_the_empty_parent_and_only_that(backing: &dyn Backing) {
    let mut store = backing.store();
    store.open().expect("opens");
    let wrong = Parent::At {
        generation: 1,
        manifest: Digest::of(b"nothing"),
    };
    assert_eq!(
        store.commit(&checkpoint(1), wrong, &calm(), WAIT),
        CommitOutcome::AuthorityLost {
            found: Some(Parent::Empty)
        }
    );
    drop(store);
    let mut store = backing.store();
    store
        .open()
        .expect("a second owner opens after the first ended");
    let first = commit_on(store.as_mut(), Parent::Empty, &checkpoint(1));
    assert_eq!(first.generation(), 1, "the first commit is generation 1");
}

fn commit_drop_reopen_gives_the_same_head(backing: &dyn Backing) {
    let parent = {
        let mut store = backing.store();
        commit_many(store.as_mut(), 3)
    };
    let mut store = backing.store();
    let opened = store.open().expect("reopens");
    let OpenOutcome::At(head) = opened.outcome else {
        panic!("the head was kept");
    };
    assert_eq!(head.parent(), parent);
    assert_eq!((head.generation, head.commit), (3, CommitId::new(3)));
    assert_eq!(engine_of(&head), payload(3));
}

fn a_second_open_is_locked_and_opens_after_a_close(backing: &dyn Backing) {
    let mut first = backing.store();
    first.open().expect("opens");
    let mut second = backing.store();
    assert_eq!(second.open().err(), Some(RestoreError::Locked));
    drop(first);
    assert!(second.open().is_ok(), "after the first ended");
}

fn a_wrong_expected_parent_is_authority_lost(backing: &dyn Backing) {
    let mut store = backing.store();
    let parent = commit_many(store.as_mut(), 2);
    let outcome = store.commit(&checkpoint(3), Parent::Empty, &calm(), WAIT);
    assert_eq!(
        outcome,
        CommitOutcome::AuthorityLost {
            found: Some(parent)
        }
    );
}

fn the_write_validates_the_checkpoint(backing: &dyn Backing) {
    let mut store = backing.store();
    let mut parent = store.open().expect("opens").parent();
    let mut many = Segments::engine(payload(1));
    for index in 0..65 {
        many.insert(format!("s{index}"), vec![1]);
    }
    let mut bad_name = Segments::engine(payload(1));
    bad_name.insert("Bad Name", vec![1]);
    let cases = [
        (
            Checkpoint::new(CommitId::new(1), 1, Segments::engine(payload(2))),
            CheckpointError::CommitMismatch,
        ),
        (
            Checkpoint::new(CommitId::new(1), 1, Segments::engine(b"not json".to_vec())),
            CheckpointError::EngineUndecodable,
        ),
        (
            Checkpoint::new(CommitId::new(1), 1, Segments::default()),
            CheckpointError::MissingEngine,
        ),
        (
            Checkpoint::new(
                CommitId::new(1),
                1,
                Segments::engine(
                    br#"{"format":1,"commit":1,"document":{"dump":{"commit":1}}}"#.to_vec(),
                ),
            ),
            CheckpointError::EngineUndecodable,
        ),
        (
            Checkpoint::new(CommitId::new(1), 1, many),
            CheckpointError::TooManySegments,
        ),
        (
            Checkpoint::new(CommitId::new(1), 1, bad_name),
            CheckpointError::InvalidSegmentName,
        ),
    ];
    for (rejected, cause) in cases {
        assert_eq!(
            store.commit(&rejected, parent, &calm(), WAIT),
            CommitOutcome::Rejected { cause }
        );
    }
    parent = commit_on(store.as_mut(), parent, &checkpoint(1));
    assert_eq!(
        store.commit(&checkpoint(1), parent, &calm(), WAIT),
        CommitOutcome::Rejected {
            cause: CheckpointError::CommitNotAfterParent
        },
        "ids only grow"
    );
}

fn pins_load_and_refusals(backing: &dyn Backing) {
    let mut store = backing.store();
    commit_many(store.as_mut(), 6);
    assert_eq!(store.pin(2, true), PinOutcome::Done { version: 1 });
    assert_eq!(store.pin(2, true), PinOutcome::Unchanged);
    assert_eq!(
        store.pin(99, true),
        PinOutcome::Refused {
            cause: PinCause::NotRetained
        }
    );
    assert_eq!(store.pin(2, false), PinOutcome::Done { version: 2 });
    assert_eq!(store.pin(2, false), PinOutcome::Unchanged);
    for generation in 1..=MAXIMUM_PINS as u64 {
        assert!(matches!(
            store.pin(generation, true),
            PinOutcome::Done { .. }
        ));
    }
    assert_eq!(
        store.pin(5, true),
        PinOutcome::Refused {
            cause: PinCause::Capacity
        }
    );
    assert_eq!(engine_of(&store.load(6).expect("the head")), payload(6));
    assert_eq!(engine_of(&store.load(3).expect("pinned")), payload(3));
    assert_eq!(
        store.load(99).err(),
        Some(RestoreError::NotRetained { generation: 99 })
    );
}

fn an_aged_out_pin_is_released_whatever_the_retention(backing: &dyn Backing) {
    let mut store = backing.store();
    let mut parent = commit_many(store.as_mut(), 1);
    assert_eq!(store.pin(1, true), PinOutcome::Done { version: 1 });
    let beyond = MAXIMUM_RETAINED_HEADS as u64 + 3;
    for commit in 2..=beyond {
        parent = commit_on(store.as_mut(), parent, &checkpoint(commit));
    }
    assert_eq!(
        engine_of(&store.load(1).expect("a pin outlives the retention")),
        payload(1)
    );
    assert_eq!(store.pin(1, false), PinOutcome::Done { version: 2 });
    assert_eq!(
        store.load(1).err(),
        Some(RestoreError::NotRetained { generation: 1 })
    );
    assert_eq!(parent.generation(), beyond);
}

fn sweep_keeps_what_is_named_and_removes_the_rest(backing: &dyn Backing) {
    let mut store = backing.store();
    commit_many(store.as_mut(), 20);
    let SweepOutcome::Swept(report) = store.sweep() else {
        panic!("a sweep");
    };
    assert!(report.deleted > 0, "the generations past the retention go");
    assert_eq!(report.chain_cut, None);
    assert_eq!(engine_of(&store.load(20).expect("head")), payload(20));
    assert_eq!(
        engine_of(&store.load(5).expect("the oldest retained")),
        payload(5)
    );
    assert_eq!(
        store.load(4).err(),
        Some(RestoreError::NotRetained { generation: 4 })
    );
}

macro_rules! over_every_store {
    ($($name:ident),+ $(,)?) => {
        mod over_memory_fs {
            use super::*;
            $(#[test]
            fn $name() {
                super::$name(&OnMemFs(MemFs::default()));
            })+
        }
        mod over_sim_fs {
            use super::*;
            $(#[test]
            fn $name() {
                super::$name(&OnSimFs(SimFs::default()));
            })+
        }
        mod over_the_real_disk {
            use super::*;
            $(#[test]
            fn $name() {
                let directory = tempfile::TempDir::new().expect("a directory");
                super::$name(&OnDisk(directory));
            })+
        }
        mod over_the_memory_store {
            use super::*;
            $(#[test]
            fn $name() {
                super::$name(&OnMemoryDisk(MemoryDisk::default()));
            })+
        }
        mod over_the_scripted_store {
            use super::*;
            $(#[test]
            fn $name() {
                super::$name(&OnScript(ScriptControl::new()));
            })+
        }
    };
}

over_every_store!(
    open_empty,
    first_commit_is_the_empty_parent_and_only_that,
    commit_drop_reopen_gives_the_same_head,
    a_second_open_is_locked_and_opens_after_a_close,
    a_wrong_expected_parent_is_authority_lost,
    the_write_validates_the_checkpoint,
    pins_load_and_refusals,
    an_aged_out_pin_is_released_whatever_the_retention,
    sweep_keeps_what_is_named_and_removes_the_rest,
);

// ---- The file store over a filesystem the tests can reach into ----

fn store_file(name: &str) -> PathBuf {
    Path::new(ROOT).join("store").join(name)
}

fn segment_file(digest: Digest) -> PathBuf {
    store_file("segments").join(digest.to_string())
}

fn manifest_file(digest: Digest) -> PathBuf {
    store_file("manifests").join(digest.to_string())
}

fn store_on(fs: &SimFs) -> FileCommitStore<SimFs> {
    FileCommitStore::new(fs.clone(), ROOT)
}

/// A store with `count` commits on `fs`, dropped, so the next open is over a lock that is free.
fn committed(fs: &SimFs, count: u64) -> Parent {
    let mut store = store_on(fs);
    commit_many(&mut store, count)
}

fn head_file(generation: u64, commit: u64, manifest: Digest) -> Vec<u8> {
    encode(&HeadFile {
        format: FORMAT,
        generation,
        commit,
        manifest,
    })
}

fn open_error(fs: &SimFs) -> RestoreError {
    store_on(fs).open().expect_err("the store is refused")
}

fn parent_manifest(parent: Parent) -> Digest {
    match parent {
        Parent::At { manifest, .. } => manifest,
        Parent::Empty => panic!("a head"),
    }
}

#[test]
fn a_swept_digest_committed_again_is_rewritten() {
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let mut parent = store.open().expect("opens").parent();
    parent = commit_on(&mut store, parent, &with_extra(1, b"shared"));
    for commit in 2..=20 {
        parent = commit_on(&mut store, parent, &checkpoint(commit));
    }
    assert!(matches!(store.sweep(), SweepOutcome::Swept(_)));
    assert!(!fs.exists(&segment_file(Digest::of(b"shared"))));
    parent = commit_on(&mut store, parent, &with_extra(21, b"shared"));
    assert_eq!(parent.generation(), 21);
    drop(store);
    let reopened = store_on(&fs).open().expect("the digest was written again");
    assert!(matches!(reopened.outcome, OpenOutcome::At(_)));
}

#[test]
fn an_uncached_corrupt_file_under_a_digest_name_is_replaced_at_the_write() {
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let parent = store.open().expect("opens").parent();
    let wanted = Digest::of(&payload(1));
    fs.plant(&segment_file(wanted), b"garbage");
    commit_on(&mut store, parent, &checkpoint(1));
    assert_eq!(fs.bytes(&segment_file(wanted)), Some(payload(1)));
}

#[test]
fn a_head_replaced_on_disk_makes_the_sweep_authority_lost_and_removes_nothing() {
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    commit_many(&mut store, 20);
    fs.plant(
        &store_file("head"),
        &head_file(7, 7, Digest::of(b"another owner")),
    );
    assert!(matches!(store.sweep(), SweepOutcome::AuthorityLost(_)));
    assert!(fs.removed().is_empty());
}

#[test]
fn orphans_beyond_one_pass_are_cleared_by_the_next() {
    let fs = SimFs::default();
    {
        let mut store = store_on(&fs);
        commit_many(&mut store, 1);
    }
    let orphans = 101;
    for index in 0..orphans {
        fs.plant(
            &store_file("segments").join(Digest::of(&[index as u8, 7]).to_string()),
            b"x",
        );
    }
    let mut store = store_on(&fs).with_listed_entries(100);
    let opened = store.open().expect("opens");
    let SweepOutcome::Swept(first) = opened.sweep else {
        panic!("a sweep at open");
    };
    assert!(first.more, "one pass is not enough");
    let SweepOutcome::Swept(second) = store.sweep() else {
        panic!("a second pass");
    };
    assert!(!second.more);
    assert_eq!(fs.names(&store_file("segments")).len(), 1);
}

#[test]
fn repeated_refused_writes_with_sweeps_keep_the_file_count_bounded() {
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let mut parent = store.open().expect("opens").parent();
    parent = commit_on(&mut store, parent, &checkpoint(1));
    for round in 0..20_u64 {
        // The write of the head's temporary is the ninth operation of a commit.
        fs.fail_at(fs.operations() + 9, IoKind::StorageFull);
        let outcome = store.commit(&checkpoint(2 + round), parent, &calm(), WAIT);
        assert!(
            matches!(outcome, CommitOutcome::NotCommitted { .. }),
            "{outcome:?}"
        );
        assert!(matches!(store.sweep(), SweepOutcome::Swept(_)));
    }
    assert!(fs.names(&store_file("segments")).len() <= 2);
    assert!(fs.names(&store_file("manifests")).len() <= 2);
    assert!(fs.names(&store_file("")).len() <= 4);
}

#[test]
fn the_head_check_tells_apart_another_head_a_bad_head_no_head_and_an_unreadable_one() {
    // Another well-formed head.
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let parent = commit_many(&mut store, 1);
    fs.plant(
        &store_file("head"),
        &head_file(2, 2, Digest::of(b"intruder")),
    );
    let outcome = store.commit(&checkpoint(2), parent, &calm(), WAIT);
    assert_eq!(
        outcome,
        CommitOutcome::AuthorityLost {
            found: Some(Parent::At {
                generation: 2,
                manifest: Digest::of(b"intruder")
            })
        }
    );
    assert!(fs.removed().is_empty());

    // A malformed head.
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let parent = commit_many(&mut store, 1);
    fs.plant(&store_file("head"), b"{not json");
    assert_eq!(
        store.commit(&checkpoint(2), parent, &calm(), WAIT),
        CommitOutcome::Corrupt {
            cause: CorruptCause::HeadMalformed
        }
    );
    assert!(fs.removed().is_empty());

    // No head.
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let parent = commit_many(&mut store, 1);
    fs.remove(&store_file("head")).expect("removed by the test");
    let before = fs.removed().len();
    assert_eq!(
        store.commit(&checkpoint(2), parent, &calm(), WAIT),
        CommitOutcome::Corrupt {
            cause: CorruptCause::HeadMissing
        }
    );
    assert_eq!(fs.removed().len(), before, "the store removed nothing");

    // An injected read error at the commit point (the tenth operation).
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let parent = commit_many(&mut store, 1);
    fs.fail_at(fs.operations() + 10, IoKind::Other);
    assert_eq!(
        store.commit(&checkpoint(2), parent, &calm(), WAIT),
        CommitOutcome::Indeterminate {
            step: CommitStep::CheckHead,
            cause: StoreCause::Io {
                kind: IoKind::Other,
                op: FsOp::Read
            }
        }
    );
    assert!(fs.removed().is_empty());
}

#[test]
fn a_poisoned_write_is_not_committed_before_the_commit_point() {
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let parent = store.open().expect("opens").parent();
    let poisoned = AtomicBool::new(true);
    assert_eq!(
        store.commit(&checkpoint(1), parent, &poisoned, WAIT),
        CommitOutcome::NotCommitted {
            cause: StoreCause::Poisoned
        }
    );
    assert!(!fs.exists(&store_file("head")));
}

// ---- Strict decode ----

#[test]
fn what_the_store_reads_is_decoded_strictly() {
    let head_cases: Vec<(&str, Vec<u8>, RestoreError)> = {
        let fs = SimFs::default();
        let parent = committed(&fs, 1);
        let manifest = parent_manifest(parent);
        let good = String::from_utf8(head_file(1, 1, manifest)).expect("text");
        let malformed = RestoreError::Corrupt {
            cause: CorruptCause::HeadMalformed,
        };
        vec![
            (
                "truncated",
                good.as_bytes()[..good.len() - 4].to_vec(),
                malformed,
            ),
            (
                "duplicate key",
                good.replacen("{", r#"{"generation":1,"#, 1).into_bytes(),
                malformed,
            ),
            (
                "unknown field",
                good.replacen("{", r#"{"extra":1,"#, 1).into_bytes(),
                malformed,
            ),
            (
                "format two",
                good.replace(r#""format":1"#, r#""format":2"#).into_bytes(),
                RestoreError::Unsupported { format: 2 },
            ),
            ("over the read limit", vec![b' '; 5_000], malformed),
            (
                "generation mismatch",
                head_file(2, 1, manifest),
                RestoreError::Corrupt {
                    cause: CorruptCause::GenerationMismatch,
                },
            ),
            (
                "commit mismatch",
                head_file(1, 2, manifest),
                RestoreError::Corrupt {
                    cause: CorruptCause::CommitMismatch,
                },
            ),
            (
                "a manifest that is not there",
                head_file(1, 1, Digest::of(b"missing")),
                RestoreError::Corrupt {
                    cause: CorruptCause::ManifestMissing,
                },
            ),
        ]
    };
    for (name, bytes, expected) in head_cases {
        let fs = SimFs::default();
        committed(&fs, 1);
        fs.plant(&store_file("head"), &bytes);
        assert_eq!(open_error(&fs), expected, "{name}");
    }
}

#[test]
fn a_manifest_or_a_segment_that_is_not_what_its_name_says_is_refused() {
    let fs = SimFs::default();
    let parent = committed(&fs, 1);
    let manifest = parent_manifest(parent);
    let original = fs.bytes(&manifest_file(manifest)).expect("the manifest");
    let decoded = decode_manifest(&original).expect("decodes");
    let (_, segment) = decoded.segments[0].clone();

    let altered = SimFs::default();
    committed(&altered, 1);
    altered.plant(&manifest_file(manifest), b"{}");
    assert_eq!(
        open_error(&altered),
        RestoreError::Corrupt {
            cause: CorruptCause::DigestMismatch
        }
    );

    let wrong_segment = SimFs::default();
    committed(&wrong_segment, 1);
    wrong_segment.plant(&segment_file(segment), b"other bytes");
    assert_eq!(
        open_error(&wrong_segment),
        RestoreError::Corrupt {
            cause: CorruptCause::DigestMismatch
        }
    );

    let missing = SimFs::default();
    committed(&missing, 1);
    missing
        .remove(&segment_file(segment))
        .expect("removed by the test");
    assert_eq!(
        open_error(&missing),
        RestoreError::Corrupt {
            cause: CorruptCause::SegmentMissing
        }
    );

    // A manifest with its segments out of order, correctly named and correctly pointed to.
    for segments in [
        vec![("zeta".to_owned(), segment), ("engine".to_owned(), segment)],
        vec![
            ("engine".to_owned(), segment),
            ("engine".to_owned(), segment),
        ],
    ] {
        let unsorted = SimFs::default();
        committed(&unsorted, 1);
        let bad = encode(&ManifestFile {
            format: FORMAT,
            generation: 1,
            commit: 1,
            parent: None,
            segments,
        });
        let digest = Digest::of(&bad);
        unsorted.plant(&manifest_file(digest), &bad);
        unsorted.plant(&store_file("head"), &head_file(1, 1, digest));
        assert_eq!(
            open_error(&unsorted),
            RestoreError::Corrupt {
                cause: CorruptCause::ManifestMalformed
            }
        );
    }
}

#[test]
fn pins_without_a_head_or_malformed_are_corrupt() {
    let empty = SimFs::default();
    {
        let mut store = store_on(&empty);
        store.open().expect("creates the directories");
    }
    empty.plant(
        &store_file("pins"),
        &encode(&PinsFile {
            format: FORMAT,
            version: 1,
            pins: Vec::new(),
        }),
    );
    assert_eq!(
        open_error(&empty),
        RestoreError::Corrupt {
            cause: CorruptCause::PinsWithoutHead
        }
    );

    let fs = SimFs::default();
    let parent = committed(&fs, 2);
    let manifest = parent_manifest(parent);
    let entry = PinEntry {
        generation: 2,
        manifest,
        made_at: 2,
    };
    fs.plant(
        &store_file("pins"),
        &encode(&PinsFile {
            format: FORMAT,
            version: 1,
            pins: vec![entry, entry],
        }),
    );
    assert_eq!(
        open_error(&fs),
        RestoreError::Corrupt {
            cause: CorruptCause::PinsMalformed
        }
    );

    let target = SimFs::default();
    committed(&target, 2);
    target.plant(
        &store_file("pins"),
        &encode(&PinsFile {
            format: FORMAT,
            version: 1,
            pins: vec![PinEntry {
                generation: 1,
                manifest: Digest::of(b"gone"),
                made_at: 1,
            }],
        }),
    );
    assert_eq!(
        open_error(&target),
        RestoreError::Corrupt {
            cause: CorruptCause::PinTargetMissing
        }
    );
}

// ---- Crash points ----

/// What a scenario promised before it was cut short.
#[derive(Debug, Default, Clone, Copy)]
struct Acknowledged {
    /// The newest generation a commit answered `Committed` for.
    generation: u64,
    /// The commit in flight when the scenario stopped had renamed its head (it answered
    /// `Indeterminate` at the directory sync): a restarted process sees that head, and a power
    /// loss may or may not keep it.
    renamed: bool,
}

/// Opens, commits `commits` checkpoints and stops wherever the filesystem was told to crash.
fn run_scenario(fs: &SimFs, commits: u64) -> Acknowledged {
    let mut seen = Acknowledged::default();
    let mut store = store_on(fs);
    let Ok(opened) = store.open() else {
        return seen;
    };
    let mut parent = opened.parent();
    for commit in 1..=commits {
        match store.commit(&checkpoint(commit), parent, &calm(), WAIT) {
            CommitOutcome::Committed {
                generation,
                manifest,
            } => {
                seen.generation = generation;
                parent = Parent::At {
                    generation,
                    manifest,
                };
            }
            CommitOutcome::Indeterminate { step, .. } => {
                seen.renamed = step == CommitStep::SyncHead;
                return seen;
            }
            _ => return seen,
        }
    }
    seen
}

/// After a crash the store opens and its head is complete. After a process restart its generation
/// is exactly the acknowledged one, plus one when the write in flight had renamed its head. After
/// a power loss it is the acknowledged one, or that plus one in the same case.
fn assert_reopens(fs: &SimFs, seen: Acknowledged, power_loss: bool, what: &str) {
    let mut store = store_on(fs);
    let opened = store
        .open()
        .unwrap_or_else(|error| panic!("{what}: the store must open, not {error:?}"));
    let generation = match opened.outcome {
        OpenOutcome::Empty => 0,
        OpenOutcome::At(head) => {
            assert_eq!(engine_of(&head), payload(head.generation), "{what}");
            head.generation
        }
    };
    let newest = seen.generation + u64::from(seen.renamed);
    let oldest = if power_loss { seen.generation } else { newest };
    assert!(
        (oldest..=newest).contains(&generation),
        "{what}: generation {generation} is not {oldest}..={newest} ({seen:?})"
    );
}

#[test]
fn a_crash_between_any_two_operations_leaves_the_old_head_or_the_new_one() {
    let dry = SimFs::default();
    run_scenario(&dry, 3);
    let total = dry.operations();
    for crash in 1..=total + 1 {
        let fs = SimFs::default();
        fs.crash_at(crash);
        let seen = run_scenario(&fs, 3);
        let process = fs.crash();
        assert_reopens(
            &process,
            seen,
            false,
            &format!("process crash at operation {crash}"),
        );
        for (index, variant) in fs.power_loss_variants(4_096).into_iter().enumerate() {
            assert_reopens(
                &variant,
                seen,
                true,
                &format!("power loss at operation {crash}, variant {index}"),
            );
        }
    }
}

#[test]
fn a_nested_or_relative_root_is_durable_level_by_level() {
    for root in ["a/b/c", "table", "./x/y"] {
        let fs = SimFs::empty();
        let mut store = FileCommitStore::new(fs.clone(), root);
        commit_many(&mut store, 2);
        drop(store);
        for (index, variant) in fs.power_loss_variants(4_096).into_iter().enumerate() {
            let opened = FileCommitStore::new(variant, root)
                .open()
                .unwrap_or_else(|error| panic!("{root} variant {index}: {error:?}"));
            let OpenOutcome::At(head) = opened.outcome else {
                panic!("{root} variant {index}: the acknowledged head is gone");
            };
            assert_eq!(head.generation, 2, "{root} variant {index}");
        }
    }
}

#[test]
fn a_completed_head_rename_is_seen_by_a_restart_and_by_some_power_losses() {
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let mut parent = store.open().expect("opens").parent();
    parent = commit_on(&mut store, parent, &checkpoint(1));
    // The second commit: the head is renamed at its eleventh operation and synced at its twelfth.
    fs.crash_at(fs.operations() + 12);
    let outcome = store.commit(&checkpoint(2), parent, &calm(), WAIT);
    assert!(
        matches!(
            outcome,
            CommitOutcome::Indeterminate {
                step: CommitStep::SyncHead,
                ..
            }
        ),
        "{outcome:?}"
    );
    let restarted = fs.crash();
    let OpenOutcome::At(head) = store_on(&restarted).open().expect("opens").outcome else {
        panic!("a head");
    };
    assert_eq!(head.generation, 2, "the rename was completed: the new head");
    let lost = fs
        .power_loss_variants(4_096)
        .into_iter()
        .filter_map(
            |variant| match store_on(&variant).open().expect("opens").outcome {
                OpenOutcome::At(head) => Some(head.generation),
                OpenOutcome::Empty => None,
            },
        )
        .collect::<Vec<_>>();
    assert!(lost.contains(&1) && lost.contains(&2), "{lost:?}");
}

#[test]
fn a_committed_answer_survives_every_power_loss() {
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    commit_many(&mut store, 3);
    for variant in fs.power_loss_variants(4_096) {
        let OpenOutcome::At(head) = store_on(&variant).open().expect("opens").outcome else {
            panic!("the commit was acknowledged, so a head is durable");
        };
        assert_eq!(head.generation, 3);
    }
}

#[test]
fn recovery_syncs_the_visible_unpin_before_it_removes_the_pinned_target() {
    // The blocker of revision 4: pins {g5} durable, g5 outside the retention; the unpin is
    // renamed and the process crashes before the sync; the next open must make the visible unpin
    // durable first, so a later power loss cannot bring {g5} back over a removed target.
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let mut parent = commit_many(&mut store, 5);
    assert!(matches!(store.pin(5, true), PinOutcome::Done { .. }));
    for commit in 6..=30 {
        parent = commit_on(&mut store, parent, &checkpoint(commit));
    }
    // The unpin is two reads, a write, a rename and then its sync: crash at the sync.
    fs.crash_at(fs.operations() + 5);
    assert!(matches!(
        store.pin(5, false),
        PinOutcome::Indeterminate { .. }
    ));
    drop(store);
    let restarted = fs.crash();
    let mut recovered = store_on(&restarted);
    let opened = recovered.open().expect("recovery opens");
    assert!(matches!(opened.sweep, SweepOutcome::Swept(_)));
    assert_eq!(
        recovered.load(5).err(),
        Some(RestoreError::NotRetained { generation: 5 }),
        "the visible unpin is what was recovered"
    );
    drop(recovered);
    for (index, variant) in restarted.power_loss_variants(4_096).into_iter().enumerate() {
        let mut again = store_on(&variant);
        again
            .open()
            .unwrap_or_else(|error| panic!("variant {index}: {error:?}"));
        assert_eq!(
            again.load(5).err(),
            Some(RestoreError::NotRetained { generation: 5 }),
            "variant {index}: the unpin stayed"
        );
    }
    assert_eq!(parent.generation(), 30);
}

// ---- Property: seeded chaos ----

struct Seeded(u64);

impl Seeded {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound.max(1)
    }
}

#[test]
fn five_hundred_seeds_of_commits_pins_sweeps_faults_crashes_and_power_losses_reopen_whole() {
    for seed in 1..=500_u64 {
        let mut random = Seeded(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let fs = SimFs::default();
        let mut store = store_on(&fs);
        let mut parent = store.open().expect("opens").parent();
        let mut next_commit = 1;
        let mut acknowledged = 0;
        let mut pinned: Vec<u64> = Vec::new();
        // Enough operations that the head moves past the 16 retained generations, so a pin that
        // is made early is the only thing keeping its generation loadable.
        for _ in 0..(20 + random.below(40)) {
            if random.below(5) == 0 {
                fs.fail_at(fs.operations() + 1 + random.below(14), IoKind::StorageFull);
            }
            match random.below(6) {
                0..=2 => match store.commit(&checkpoint(next_commit), parent, &calm(), WAIT) {
                    CommitOutcome::Committed {
                        generation,
                        manifest,
                    } => {
                        acknowledged = generation;
                        parent = Parent::At {
                            generation,
                            manifest,
                        };
                        next_commit += 1;
                    }
                    CommitOutcome::NotCommitted { .. } | CommitOutcome::Rejected { .. } => {
                        next_commit += 1;
                    }
                    _ => break,
                },
                3 => {
                    // The oldest generation still retained is the one most likely to leave it.
                    let oldest = acknowledged.saturating_sub(15).max(1);
                    let generation = oldest + random.below(acknowledged.saturating_sub(oldest) + 1);
                    match store.pin(generation, true) {
                        PinOutcome::Done { .. } if !pinned.contains(&generation) => {
                            pinned.push(generation);
                        }
                        PinOutcome::Indeterminate { .. } | PinOutcome::AuthorityLost => break,
                        _ => {}
                    }
                }
                4 => {
                    // The pin is forgotten only once its release is acknowledged.
                    if let Some(generation) = pinned.last().copied() {
                        match store.pin(generation, false) {
                            PinOutcome::Done { .. } | PinOutcome::Unchanged => {
                                pinned.pop();
                            }
                            // The release may have landed: the pin is no longer promised.
                            PinOutcome::Indeterminate { .. } => {
                                pinned.pop();
                                break;
                            }
                            PinOutcome::AuthorityLost => break,
                            _ => {}
                        }
                    }
                }
                _ => {
                    if matches!(store.sweep(), SweepOutcome::AuthorityLost(_)) {
                        break;
                    }
                }
            }
        }
        drop(store);
        let after = if random.below(2) == 0 {
            fs.crash()
        } else {
            let variants = fs.power_loss_variants(64);
            let pick = random.below(variants.len() as u64) as usize;
            variants.into_iter().nth(pick).expect("a variant")
        };
        let mut reopened = store_on(&after);
        let opened = reopened
            .open()
            .unwrap_or_else(|error| panic!("seed {seed}: {error:?}"));
        let generation = match opened.outcome {
            OpenOutcome::At(head) => {
                let named: serde_json::Value =
                    serde_json::from_slice(head.segments.get("engine").expect("an engine segment"))
                        .expect("json");
                assert_eq!(
                    named["commit"].as_u64(),
                    Some(head.commit.get()),
                    "seed {seed}: the payload is the commit the head names"
                );
                head.generation
            }
            OpenOutcome::Empty => 0,
        };
        // The head is the last commit that was acknowledged, or the one attempt after it that
        // reached the disk before the crash and was never acknowledged.
        assert!(
            (acknowledged..=acknowledged + 1).contains(&generation),
            "seed {seed}: generation {generation} is neither the acknowledged {acknowledged} \
             nor the next"
        );
        // Every pin the store acknowledged and nobody released is still there to load.
        for generation in &pinned {
            reopened
                .load(*generation)
                .unwrap_or_else(|error| panic!("seed {seed}: pin {generation}: {error:?}"));
        }
    }
}

// ---- Defects of the first review ----

#[test]
fn an_extra_segment_with_the_bytes_of_a_manifest_is_still_written_as_a_segment() {
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let parent = store.open().expect("opens").parent();
    let first = commit_on(&mut store, parent, &checkpoint(1));
    let manifest_bytes = fs
        .bytes(&manifest_file(parent_manifest(first)))
        .expect("the manifest");
    let second = commit_on(&mut store, first, &with_extra(2, &manifest_bytes));
    assert_eq!(second.generation(), 2);
    drop(store);
    assert!(
        fs.exists(&segment_file(Digest::of(&manifest_bytes))),
        "a hit in the manifests' cache does not stand for the segments' directory"
    );
    let reopened = store_on(&fs).open().expect("the acknowledged head opens");
    assert!(matches!(reopened.outcome, OpenOutcome::At(_)));
}

#[test]
fn poison_during_the_commit_point_check_stops_the_head_and_after_it_does_not() {
    use std::sync::Arc;
    // Operations of a second commit of a new segment: the head is read at the tenth, renamed at
    // the eleventh.
    for (at, committed) in [(10, false), (11, true)] {
        let fs = SimFs::default();
        let mut store = store_on(&fs);
        let parent = commit_many(&mut store, 1);
        let poison = Arc::new(AtomicBool::new(false));
        let raised = Arc::clone(&poison);
        fs.on_operation(fs.operations() + at, move || {
            raised.store(true, std::sync::atomic::Ordering::Release);
        });
        let outcome = store.commit(&checkpoint(2), parent, &poison, WAIT);
        if committed {
            assert!(
                matches!(outcome, CommitOutcome::Committed { generation: 2, .. }),
                "{outcome:?}"
            );
        } else {
            assert_eq!(
                outcome,
                CommitOutcome::NotCommitted {
                    cause: StoreCause::Poisoned
                }
            );
            drop(store);
            let OpenOutcome::At(head) = store_on(&fs).open().expect("opens").outcome else {
                panic!("a head");
            };
            assert_eq!(head.generation, 1, "the poisoned write never landed");
        }
    }
}

#[test]
fn numbers_read_from_disk_never_panic_and_are_refused() {
    let digest = Digest::of(b"parent");
    let manifest = |generation: u64, parent: u64| {
        let head = format!(r#"{{"format":1,"generation":{generation},"commit":5,"#);
        let link = format!(r#""parent":{{"generation":{parent},"manifest":"{digest}"}},"#);
        format!(r#"{head}{link}"segments":[]}}"#)
    };
    let malformed = RestoreError::Corrupt {
        cause: CorruptCause::ManifestMalformed,
    };
    assert_eq!(
        decode_manifest(manifest(u64::MAX, u64::MAX).as_bytes()),
        Err(malformed)
    );
    assert!(decode_manifest(manifest(u64::MAX, u64::MAX - 1).as_bytes()).is_ok());
}

#[test]
fn load_reads_what_it_needs_and_names_what_is_wrong() {
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let mut parent = commit_many(&mut store, 1);
    let mut digests = vec![parent_manifest(parent)];
    for commit in 2..=5 {
        parent = commit_on(&mut store, parent, &checkpoint(commit));
        digests.push(parent_manifest(parent));
    }
    let third = digests[2];
    fs.remove(&manifest_file(third))
        .expect("removed by the test");
    assert_eq!(
        engine_of(&store.load(5).expect("the head needs nothing older")),
        payload(5)
    );
    assert_eq!(
        engine_of(&store.load(4).expect("its parent is intact")),
        payload(4)
    );
    for generation in [3, 2, 1] {
        assert_eq!(
            store.load(generation).err(),
            Some(RestoreError::Corrupt {
                cause: CorruptCause::ManifestMissing
            }),
            "generation {generation} lies beyond the missing manifest"
        );
    }
    assert_eq!(
        store.load(99).err(),
        Some(RestoreError::NotRetained { generation: 99 })
    );
    fs.plant(&manifest_file(digests[4]), b"{}");
    assert_eq!(
        store.load(5).err(),
        Some(RestoreError::Corrupt {
            cause: CorruptCause::DigestMismatch
        }),
        "a corrupt head manifest is corrupt, not unavailable"
    );
}

#[test]
fn a_pins_file_replaced_while_the_new_one_is_staged_is_authority_lost() {
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    commit_many(&mut store, 3);
    assert_eq!(store.pin(1, true), PinOutcome::Done { version: 1 });
    let intruder = encode(&PinsFile {
        format: FORMAT,
        version: 2,
        pins: Vec::new(),
    });
    let planted = fs.clone();
    // The write of a pins file: its temporary, the two reads of the compare-and-set, the rename.
    fs.on_operation(fs.operations() + 2, move || {
        planted.plant(&store_file("pins"), &intruder);
    });
    assert_eq!(store.pin(2, true), PinOutcome::AuthorityLost);
    assert_eq!(
        fs.bytes(&store_file("pins")).map(|bytes| bytes.len()),
        Some(
            encode(&PinsFile {
                format: FORMAT,
                version: 2,
                pins: Vec::new(),
            })
            .len()
        ),
        "the intruder's file was not overwritten"
    );
}

#[test]
fn an_age_out_whose_outcome_is_in_doubt_is_indeterminate() {
    let fs = SimFs::default();
    let mut store = FileCommitStore::new(fs.clone(), ROOT).with_pin_age(2);
    let mut parent = commit_many(&mut store, 1);
    assert_eq!(store.pin(1, true), PinOutcome::Done { version: 1 });
    for commit in 2..=5 {
        parent = commit_on(&mut store, parent, &checkpoint(commit));
    }
    // Staging, two reads, the rename, then the directory sync, which fails.
    fs.crash_at(fs.operations() + 5);
    assert!(matches!(store.sweep(), SweepOutcome::Indeterminate { .. }));
    assert_eq!(parent.generation(), 5);
}

#[test]
fn a_sweep_goes_on_past_a_page_of_entries_it_cannot_remove_and_meets_them_again_when_they_clear() {
    let fs = SimFs::default();
    // Pages of two, and four orphans that refuse removal, more than a page of them.
    let mut store = store_on(&fs).with_listed_entries(2);
    commit_many(&mut store, 1);
    let mut orphans: Vec<_> = (0..5_u8)
        .map(|n| segment_file(Digest::of(&[n, 7])))
        .collect();
    orphans.sort();
    for orphan in &orphans {
        fs.plant(orphan, b"x");
    }
    let (refused, reachable) = orphans.split_at(4);
    for orphan in refused {
        fs.refuse_remove(orphan);
    }

    let mut failures = 0;
    let mut deleted = 0;
    for _ in 0..8 {
        match store.sweep() {
            SweepOutcome::Swept(report) => {
                failures += usize::from(report.failure.is_some());
                deleted += report.deleted;
            }
            other => panic!("the sweep ended: {other:?}"),
        }
    }
    assert!(failures > 0, "the refusals are reported");
    assert!(deleted > 0, "the page of refusals did not stop the sweep");
    assert!(
        !fs.exists(&reachable[0]),
        "the entry behind a page of refusals was reached and removed"
    );
    for orphan in refused {
        assert!(fs.exists(orphan), "an entry that refuses survives");
    }

    // The refusals clear: the cursor wraps and the entries are met again, not left for good.
    fs.allow_remove_all();
    for _ in 0..8 {
        let _ = store.sweep();
    }
    for orphan in &orphans {
        assert!(
            !fs.exists(orphan),
            "an entry whose refusal cleared was removed"
        );
    }
}

#[test]
fn a_head_with_the_same_generation_and_manifest_and_another_commit_is_corrupt_at_the_check() {
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let parent = commit_many(&mut store, 1);
    fs.plant(
        &store_file("head"),
        &head_file(1, 9, parent_manifest(parent)),
    );
    assert_eq!(
        store.commit(&checkpoint(2), parent, &calm(), WAIT),
        CommitOutcome::Corrupt {
            cause: CorruptCause::CommitMismatch
        }
    );
    assert!(fs.removed().is_empty());
}

#[test]
fn a_head_of_generation_zero_is_no_head() {
    let fs = SimFs::default();
    committed(&fs, 1);
    fs.plant(&store_file("head"), &head_file(0, 1, Digest::of(b"zero")));
    assert_eq!(
        open_error(&fs),
        RestoreError::Corrupt {
            cause: CorruptCause::HeadMalformed
        }
    );
}

#[test]
fn a_request_outside_the_retention_is_answered_without_reading_the_head_manifest() {
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let parent = commit_many(&mut store, 30);
    fs.remove(&manifest_file(parent_manifest(parent)))
        .expect("removed by the test");
    assert_eq!(
        store.load(2).err(),
        Some(RestoreError::NotRetained { generation: 2 }),
        "no file is read to say a generation is outside the retention"
    );
    assert_eq!(
        store.load(30).err(),
        Some(RestoreError::Corrupt {
            cause: CorruptCause::ManifestMissing
        }),
        "the head itself is read, and what is wrong with it is named"
    );
}

/// Writes a manifest whose one segment is digest-valid bytes that are no checkpoint, under the
/// generation `generation`, and returns the manifest's digest.
fn plant_unreadable_checkpoint(fs: &SimFs, generation: u64, commit: u64) -> Digest {
    let bytes = b"not an engine payload";
    let segment = Digest::of(bytes);
    fs.plant(&segment_file(segment), bytes);
    let manifest = encode(&ManifestFile {
        format: FORMAT,
        generation,
        commit,
        parent: None,
        segments: vec![("engine".to_owned(), segment)],
    });
    let digest = Digest::of(&manifest);
    fs.plant(&manifest_file(digest), &manifest);
    digest
}

#[test]
fn a_pinned_or_retained_checkpoint_that_is_not_a_checkpoint_is_corrupt_at_open_load_and_pin() {
    // A pin at open.
    let fs = SimFs::default();
    committed(&fs, 3);
    let digest = plant_unreadable_checkpoint(&fs, 1, 1);
    fs.plant(
        &store_file("pins"),
        &encode(&PinsFile {
            format: FORMAT,
            version: 1,
            pins: vec![PinEntry {
                generation: 1,
                manifest: digest,
                made_at: 1,
            }],
        }),
    );
    // A pin names the checkpoint the chain has for its generation: another one, valid or not,
    // is a conflicting pin.
    assert_eq!(
        open_error(&fs),
        RestoreError::Corrupt {
            cause: CorruptCause::GenerationMismatch
        }
    );

    // A retained generation, at load and at pin.
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    let first = commit_many(&mut store, 1);
    let second = commit_on(&mut store, first, &checkpoint(2));
    let bytes = b"not an engine payload";
    let bad = Digest::of(bytes);
    fs.plant(&segment_file(bad), bytes);
    // Rewrite generation 1's manifest in place of the real one, and point generation 2 at it.
    let broken = encode(&ManifestFile {
        format: FORMAT,
        generation: 1,
        commit: 1,
        parent: None,
        segments: vec![("engine".to_owned(), bad)],
    });
    let broken_digest = Digest::of(&broken);
    fs.plant(&manifest_file(broken_digest), &broken);
    let successor = decode_manifest(
        &fs.bytes(&manifest_file(parent_manifest(second)))
            .expect("the manifest"),
    )
    .expect("decodes");
    let relinked = encode(&ManifestFile {
        parent: successor.parent.map(|parent| ParentRef {
            generation: parent.generation,
            manifest: broken_digest,
        }),
        ..successor
    });
    let relinked_digest = Digest::of(&relinked);
    fs.plant(&manifest_file(relinked_digest), &relinked);
    fs.plant(&store_file("head"), &head_file(2, 2, relinked_digest));
    drop(store);
    let mut reopened = store_on(&fs);
    reopened.open().expect("the head itself is whole");
    assert_eq!(
        reopened.load(1).err(),
        Some(RestoreError::Corrupt {
            cause: CorruptCause::Checkpoint(CheckpointError::EngineUndecodable)
        })
    );
    assert_eq!(
        reopened.pin(1, true),
        PinOutcome::Refused {
            cause: PinCause::Corrupt
        }
    );
}

#[test]
fn the_real_disk_lists_a_page_at_a_time_from_the_cursor_and_starts_over_when_it_is_gone() {
    let directory = tempfile::TempDir::new().expect("a directory");
    for index in 0..10 {
        std::fs::write(directory.path().join(format!("name-{index}")), b"x").expect("a file");
    }
    // Every name is reached once, page by page, each page from the last name of the one before.
    let mut seen = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let (names, more) = RealFs
            .list(directory.path(), after.as_deref(), 4)
            .expect("a page");
        assert!(names.len() <= 4, "a page is at most the page size");
        after = names.last().cloned();
        seen.extend(names);
        if !more {
            break;
        }
    }
    seen.sort();
    assert_eq!(
        seen,
        (0..10)
            .map(|index| format!("name-{index}"))
            .collect::<Vec<_>>()
    );

    // A cursor the directory no longer holds starts again from the first name.
    let (first, _) = RealFs
        .list(directory.path(), None, 2)
        .expect("the first page");
    let gone = first.last().expect("a name").clone();
    std::fs::remove_file(directory.path().join(&gone)).expect("removed");
    let (again, more) = RealFs
        .list(directory.path(), Some(&gone), 2)
        .expect("a page from a gone cursor");
    assert_eq!(again.len(), 2);
    assert!(more);
    assert!(!again.contains(&gone));
}

#[test]
fn a_retained_generation_loads_from_the_chain_whether_or_not_it_is_pinned() {
    let fs = SimFs::default();
    let mut store = store_on(&fs);
    commit_many(&mut store, 3);
    let before = store.load(2).expect("generation 2 loads from the chain");
    assert_eq!(
        store.pin(2, true),
        PinOutcome::Done { version: 1 },
        "a retained generation can be pinned"
    );
    let pinned = store.load(2).expect("generation 2 loads");
    assert_eq!(pinned.generation, 2);
    assert_eq!(
        pinned.manifest, before.manifest,
        "the pin names the chain's own"
    );
}
