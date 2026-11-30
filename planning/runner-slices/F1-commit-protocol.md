# F1. Commit protocol (slice design note)

Revision 6, 2026-11-29 (built from revision 4; verdict-four items D1 to D12 resolved; code review one fixed, section 14).
Governs `planning/in-host-runner.md` A1, R-order, A16's F1 row and round-nine finding 8, under
`planning/coding-style.md` and `planning/storage-architecture.md`. One worker: `crates/df-table-host` and its
`built-interfaces.md` entry. #1957 is open: F1 refuses to start over a saved head.

## 1. The protocol

- **One writer.** The adapter lives on the committer thread from `open` to drop (the file adapter holds
  `store/head.lock` that long, even after a terminal outcome); every head and pins write is a compare-and-set
  against what it made durable.
- **Recovery only adds or selects.** Nothing named by the durable head, its retained ancestors or a pin is deleted or
  rebound to other bytes until a newer head and pin set are durable (section 5).
- **One write at a time.** During a write the owner serves reads and fence updates only; the rest waits (refused
  retryable past `commit_alarm_ms`).
- **One fence check, at handoff.** An update served during a write applies at once to later handoffs and deliveries; the
  write stands, and its output is filtered against the fence state **at each delivery**.
- **Definite outcomes or the process ends.** A write past the commit-point check, or not back by `commit_fault_ms`,
  completes or the host exits 69 `StoreFault` or 70 `FenceLost` (`hosted-placement.md` 2.4).

## 2. Files (all in `crates/df-table-host`)

| Path | Change |
| --- | --- |
| `engine/commit.rs`, `commit/{fs,format,file,memory,sim_fs,conformance_tests}.rs`, `engine/committer.rs`, `engine/fence.rs` | sections 3 to 5, 7, 8 |
| `engine/owner.rs`, `owner/{save,batch,force,submit,reads,observe,wire_view}.rs`, new `owner/{wait,publish,parked}.rs`, `engine/handle.rs` | section 6 |
| `engine/{report,setup,limits,audit,audit_fields,format,request,routes,adapters,machine_io,fixtures}.rs`, tests, `owner_latency/real.rs`; `options.rs`, `serve.rs`, `state.rs`, `main.rs`, `tests/{serve_listen,production_surface,store_fault_exit}.rs` | sections 8 to 10 |

## 3. Store layout and filesystem contract

```
<root>/store/head.lock        empty; created once, never renamed or deleted
<root>/store/head             {"format":1,"generation":G,"commit":C,"manifest":"<hex>"}
<root>/store/pins             {"format":1,"version":V,"pins":[{"generation":g,"manifest":"<hex>","made_at":G0}]}
<root>/store/manifests/<hex>  {"format":1,"generation":G,"commit":C,"parent":{"generation":G-1,"manifest":"<hex>"}|null,
                               "segments":[["engine","<hex>"],...]}
<root>/store/segments/<hex>   raw bytes
<dir>/.<name>.<pid>.<n>.tmp   every temporary, in its destination's directory
```

`<hex>` is the SHA-256 of the file's bytes. **Strict decode** (`commit/format.rs`, one decoder for commit and open):
`deny_unknown_fields`; serde refuses duplicate struct keys; `segments` and `pins` are arrays strictly ascending by name or
generation (else `Corrupt`), at most 64 and 4; names `[a-z0-9_]{1,64}`; digests 64 lowercase hex equal to the content's
hash; `format` other than 1 is `Unsupported`; head and manifest agree on `generation` and `commit`; `parent` is null
exactly at generation 1; pins without a head is `Corrupt`. **Engine payload v1** (segment `engine`):
`{"format":1,"commit":C,"document":CheckpointDocument}`, envelope `deny_unknown_fields`, `C` = `document.dump.commit` =
the checkpoint's commit. **Assumptions:** Linux ext4 (`data=ordered`) or XFS on a local disk, not NFS, FUSE or overlay
upper layers; a rename in one directory is atomic; `fsync` of a file persists its bytes, of a directory the entries
created, renamed or removed in it; flock (`File::try_lock`) ends with the process; no rename crosses directories.
**Windows dev:** `sync_dir` is a no-op and the adapter reports `Durability::ProcessCrashOnly` (visible to later
processes, not power-safe). `StoreFs` (`commit/fs.rs`; `RealFs`, `MemFs`, test-only `SimFs`) has the operations of
section 5, failing `FsError { kind, op }`; `open_lock` is create-or-open plus `try_lock` (`WouldBlock` is `Locked`),
`write_new` create-exclusive plus `sync_all`, `hash` streams, `list(dir, max)` returns `(names, more)`.

## 4. The storage port (memory, scripted, file; later PostgreSQL)

```rust
pub trait CommitStore: Send {                       // owned by the committer thread, never shared
    fn open(&mut self) -> Result<Opened, RestoreError>;             // lock or epoch, recover, stabilize, sweep
    fn commit(&mut self, checkpoint: &Checkpoint, expected: Parent, poison: &AtomicBool, remaining: Duration)
        -> CommitOutcome;
    fn pin(&mut self, generation: u64, pinned: bool) -> PinOutcome;
    fn load(&mut self, generation: u64) -> Result<Head, RestoreError>;
    fn sweep(&mut self) -> SweepOutcome;
}
pub enum Parent { Empty, At { generation: u64, manifest: Digest } }     // Empty: the first commit of a fresh store
pub struct Checkpoint { .. }   // private fields: Checkpoint::new(commit, inputs, Segments); Segments is name-ordered
// Opened { outcome: OpenOutcome::{Empty | At(Head { generation, commit, manifest, segments })}, durability, sweep }
pub enum CommitOutcome {
    Committed { generation: u64, manifest: Digest },
    NotCommitted { cause: StoreCause },              // transient; the head was never renamed (objects may exist); inputs may retry
    Rejected { cause: CheckpointError },             // S1; permanent: the same state fails again
    AuthorityLost { found: Option<Parent> },         // a well-formed head that is not `expected`
    Corrupt { cause: CorruptCause },                 // the head at S4 is missing (with a head expected), malformed or unsupported
    Indeterminate { step: CommitStep, cause: StoreCause },  // S4 read failed, or S5, S6
}
pub enum PinOutcome { Done { version }, Unchanged, Refused { cause: PinCause }, NotDone { cause }, AuthorityLost,
                      Indeterminate { cause } }
pub enum SweepOutcome { Swept(SweepReport), Failed { cause: StoreCause }, AuthorityLost }
pub enum RestoreError { Locked, Corrupt { cause }, Unsupported { format }, Unavailable { cause },
                        NotRetained { generation }, AuthorityLost }
```

`StoreCause { Io { kind, op }, Poisoned }`; `CheckpointError { TooLarge, TooManySegments, InvalidSegmentName,
MissingEngine, EngineUndecodable, CommitMismatch, CommitNotAfterParent, CounterExhausted }`; `CorruptCause { HeadMissing,
HeadMalformed, ManifestMissing, ManifestMalformed, DigestMismatch, SegmentMissing, GenerationMismatch, CommitMismatch,
PinsMalformed, PinTargetMissing, PinsWithoutHead, Checkpoint(CheckpointError) }`; `PinCause { NotRetained, Capacity }`;
`CommitStep { CheckHead, Rename, SyncHead }`. **`Checkpoint::validate`** (count, names, bytes, `engine` present and decoding
with the checkpoint's commit) runs in every adapter at S1 and at `open` on the head, so a `Committed` checkpoint always
opens. **Counters (D1):** the generation, the pins version and the commit id never wrap: a spent counter is `Rejected {
CounterExhausted }` (a pin: `Refused { Capacity }`), and a new commit id must exceed the head's (`CommitNotAfterParent`),
which the ancestor walk relies on. **`load(g)` (D2)** resolves the head, then a retained ancestor of the walk (at most 16),
then a pin, else `NotRetained`; a resolved generation with a missing or wrong file is `Corrupt`, an unreadable one
`Unavailable`. **PostgreSQL** (#1841): `open` takes the owner epoch; `commit` is one transaction with a CAS on `(generation,
manifest)` and the epoch, timeout `remaining`; a lost acknowledgement is `Indeterminate`, a failed CAS or epoch
`AuthorityLost`; `pin` and `sweep` check the epoch. The file adapter ignores `remaining` (the fault deadline covers an
fsync). `MemoryCommitStore` is the file algorithm over `MemFs`, a handle over a shared `MemoryDisk` (the lock is released
on drop; it also holds `records`, `latest`), so tests reopen or double-open it; `ScriptedCommitStore` adds `ScriptControl`
(shared with `DevControls.commit`): `ScriptedCommit::{Outcome(CommitOutcome), Lands (commit for real, answer lost), Blocks}`.

## 5. Algorithms and the crash proof (file adapter)

| Open | Action (only adds, reads or syncs until the sweep) | Failure |
| --- | --- | --- |
| O1 | `create_dir` root, `store/`, `manifests/`, `segments/`, each then `sync_dir` of its parent | `Unavailable` |
| O2 | `open_lock(store/head.lock)`, then `sync_dir(store/)` | `Locked`, `Unavailable` |
| O3 | decode `head`, its manifest, read its segments (kept), `validate`; decode `pins`, each target manifest, `hash` its segments (each digest once) | `Corrupt`, `Unsupported`, `Unavailable` |
| O4 | **stabilize**: `sync_file` the head, pins and every file O3 verified; `sync_dir` `segments/`, `manifests/`, `store/` | `Unavailable`, nothing deleted |
| O5 | `Stable { head, pins, version }`, live cache = verified digests; `sweep`. No head and no pins: `Empty`. Open never selects another head than the visible one | an ordinary sweep failure is reported in `Opened.sweep` (open succeeds); `AuthorityLost` fails open (`RestoreError::AuthorityLost`) |

| Commit | Action, only in `Stable`, against `expected`; never deletes | Failure |
| --- | --- | --- |
| S0 | `expected` is the adapter's own head, else | `AuthorityLost { found: own head }` |
| S1 | `poison` clear; `validate`; the commit exceeds the head's; generation + 1 does not wrap | `NotCommitted { Poisoned }`, `Rejected` |
| S2 | per segment: in the live cache, skip; else `segments/<hex>` exists and `hash` matches, cache and skip; else `write_new` a sibling temporary, `rename` it to `segments/<hex>` (a name is only bound to bytes hashing to it; what the head or a pin names is cached at O3 and never rewritten); then `sync_dir(segments/)` | `NotCommitted` |
| S3 | the manifest (generation `expected + 1`) the same way, `sync_dir(manifests/)`; `write_new` the head temporary in `store/` | `NotCommitted` |
| S4 | **commit-point check**: `poison` clear; `read(head)` decodes to exactly `expected`; **a missing head matches only `Parent::Empty` (D1)** | `NotCommitted { Poisoned }`; another well-formed head `AuthorityLost`; missing with a head expected, malformed, unsupported `Corrupt`; read error `Indeterminate { CheckHead }` |
| S5 | `rename` the temporary to `head`; nothing cancels from here | `Indeterminate { Rename }` |
| S6 | `sync_dir(store/)`; `Stable` moves to the new head; `Committed` | `Indeterminate { SyncHead }` |

**Pins.** `pin(g, true)`: already pinned is `Unchanged`; `g` must be the head or a retained ancestor that verifies
(`Refused { NotRetained }`), within `MAXIMUM_PINS` (`Capacity`). `pin(g, false)` checks only the pin set, so an aged-out
pin is always releasable. A write: temporary with `version + 1`; CAS against the SHA-256 of the head and pins **files**
this adapter made durable (not the version: a different same-version pin set fails it, D2), else `AuthorityLost`; `write_new`
failing is `NotDone`; `rename` or `sync_dir(store/)` failing is `Indeterminate`. **Aging (D2):** pins older than
`MAXIMUM_PIN_AGE_GENERATIONS` are released at the start of each sweep (`store.pin_expired`); callers unpin once the
superseding commit is `Committed` (S5: `Starting`). **Sweep** (`Stable`, on the committer thread between jobs, after a
commit's answer was sent, so a job handed meanwhile waits in the one-slot channel and the owner's alarm covers it): at O5,
after `NotCommitted` or `Rejected`, every `SWEEP_EVERY_COMMITS`. It re-checks the CAS (else `AuthorityLost`, nothing
removed). Live: the head, its ancestors by `parent` up to `MAXIMUM_RETAINED_HEADS` (each one generation below its child,
with a smaller commit; a missing or invalid one ends the walk, `chain_cut`; **an unreadable one fails the sweep before any
removal**), pinned manifests and their segments. It lists `segments/` and `manifests/` (every non-live name, temporaries
included) and `store/` (only `.*.tmp`), at most `MAXIMUM_LISTED_ENTRIES` names a directory; live names are few (at most 16
manifests, 1,024 segments, 4 pins), so each full pass removes at least the cap minus those and `more` waits for the next. It
syncs changed directories and evicts removed digests from the cache; a failed remove or sync is `Failed` (harmless); a full
disk makes S2 `NotCommitted`. **After `AuthorityLost`, `Corrupt`, `Indeterminate`, `Poisoned` or a terminal pin outcome the
committer answers, drops the adapter and ends**: no sweep or other call follows. **Proof.** A crash keeps completed
operations; a power loss, synced state plus either outcome of each unsynced rename, create or remove. Invariant: every file
a visible or durable head or pin set names exists, valid. (a) Commit removes nothing and syncs all the new head names before
S5: a crash leaves the old head or, from S5, the new one, both complete; after a completed S5 a restarted process sees the new
head, and only a power loss before S6 may bring the old one back; after `Committed`, the new one (D3). (b) Open removes
nothing before the visible head and pins are durable (the three `sync_dir(store/)` of O1, O2 and O4 and the file syncs); after
that no other state can reappear, and the sweep removes only what neither names. (c) The compound case (rename, crash, open,
sweep, power loss) is (b). (d) Pins likewise. (e) In-process sweeps run only in `Stable`. Ancestors are never needed to load a
head.

## 6. The owner

**Channels.** `EngineHandle` sends a `Command` by `lane()` (`Control`: `Fence`; `Read`: `only_reads()`, now with `History`,
`Trace`, `Receipt`; `Mutation`: the rest) with `try_send` (full: `MailboxFull`, retryable), then `try_send`s a capacity-one
`wake`; the committer wakes it too, and the owner blocks only on `wake.recv_timeout`. **`Serving` order** (`owner.rs turn`):
fence updates, `keep_house`, reads (`READS_PER_TURN`), ready parked work, the carried mutation or the mutation lane in arrival
order, then a queue batch; a read waits at most one owner step. `serve_submits` takes submits from the mutation lane (another
mutation ends it and is carried); submitters are answered when the batch serving their input publishes. **Handoff.**
`commit_world(working, claim)` checks the claim, builds the `CheckpointDocument` (`build_ms`) and hands it with `expected`
and `poison` to the committer, which serializes, validates and commits. Storage times use `OpenedStore`'s monotonic clock.
**`Writing`** (`owner/wait.rs await_write`; the owner thread stays inside `commit_world`, so the batch stays in progress and
its callers keep waiting). Each iteration: (1) the answer, if it came, wins over a deadline passed meanwhile, and the control
lane is drained once more before anything is published (a fence queued before the answer applies to its output); (2) past
`commit_fault_ms` (or `stop`'s wait) fault `Deadline`; past `commit_alarm_ms`, once, `commit.alarm`; (3) every waiting fence
update, at most the control lane's capacity per pass; (4) one read; (5) past the alarm, one mutation, **the carried one first**,
answered `StoreUnavailable` (retryable, not admitted); then the wake wait (`WRITING_TICK`). Nothing else runs (no reap).

| Answer | Owner |
| --- | --- |
| `Committed` | `publish_committed`; `COMMIT applied` |
| `NotCommitted` | `fail_batch` as today (`table_busy`, ids released, dice returned, backoff); force `CommitFailed`; held work `WorkEnd::NotCommitted` |
| `Rejected` | dice returned, inputs finished `Declined`, callers `CheckpointRejected { cause }` (final); held work `WorkEnd::Rejected` |
| `AuthorityLost` / `Corrupt`, `Indeterminate`, dropped answer, committer panic | fault `AuthorityLost` (exit 70) / `Corrupt`, `Storage`, `LostAnswer`, `Panic` (exit 69) |

**Fault:** set `poison` on the write out; finish parked items `Fault`; the callers waiting are answered `StoreFault { class }`
as they unwind; then the loop publishes `Ended::StoreFault { class }` or `FenceLost` and `Terminal` answers every later
command `StoreFault`; nothing is published, released or retried; a late answer, if the process is still alive, is
`commit.late_answer`. A panic of the store is caught on the committer thread (`Lost { panicked }`, class `Panic`). **Publication:**
`owner/publish.rs` swaps the published table, on four paths: `Committed`; `Unchanged` (equal `durable_hash`, no write);
forced; parked work. Order: swap, staged events, finish inputs, narration, broker requests, replies. **Delivery (D5):**
`DeliveryFilter::admits(recipient, &FenceState)` runs whenever output is built for one recipient, against the fence state
of that moment: a served `MachineView` and a `Projection` (not the `intent_view` read a route makes to fill an intent), and
the reply of a `Submit` for the sender's seat. Withheld is `EngineError::Withheld { reason }` (retryable); the input stays
committed and nothing is recommitted when the hold clears. A wire receipt is built from the turn the owner kept: the live one
from the reply (so it is withheld with it), a repeat from the owner's `Receipt` read (a delivery, `handle.receipt`), **not**
from the operator `trace`. F1 rules: `Paused` withholds all; `SeatHeld(s)` or a revoked `s` withholds `Seat(s)`; operator
reads (`dump`, `queue`, `health`, `describe`, `history`, `trace`) are not deliveries. S1 adds per-item recipients, moments and
stamps; S2's `Stop` cuts outstanding polls.

## 7. Fences and held work (R-order; finding 8)

```rust
pub enum FenceKey { RunGeneration, Scene { scene }, SafetyProfile, Host, Membership { seat } }
pub enum HoldKey { Paused, SeatHeld { seat } }
pub struct FenceClaim { .. }  // FenceClaim::new(expect: Vec<(FenceKey, u64)>, holds: Vec<HoldKey>, step: Option<StepRef>)
pub enum FenceVerdict { Pass, Invalidated { key, expected, found }, Held { keys }, Departed { seat, operation },
                        Restamp { expected, found } }
pub enum FenceUpdate { Set { key }, Hold { hold }, Clear { hold }, Depart { departure }, Revoke { seat } }
```

`FenceClaim::new` refuses over `MAXIMUM_CLAIM_KEYS` keys or `MAXIMUM_CLAIM_HOLDS` holds. Precedence: `Invalidated`,
`Departed`, `Held` (all set holds of the claim), `Restamp` (`SafetyProfile` behind), `Pass`. `Depart { seat, operation,
after_index }` ends only that operation's later steps; `Revoke(s)` raises `Membership(s)` and withholds `Seat(s)`. Updates
are atomic on the owner, audited `fence.update`, in memory in F1; S1 adds `Group` and `Read` keys; S3 maps its controls
(X-card: hold and withhold the moment; End: `Set(RunGeneration)` at serve, its record first in the next commit; portal
silence: `SeatHeld` per signed-in seat). Engine batches claim `FenceClaim::none()`. Route `POST /dev/engine/fence`, body
`FenceRequest` (a `FenceUpdate`), reply `FenceReport`; no CLI verb. **`HeldWork`** (first producer S1; a fake in F1 tests):
`operation`, `claim`, `retained_bytes`, `rebuild(&published) -> Result<Rebuilt { table, claim }, FenceVerdict>` (the claim it
is now built on, so `Restamp` is a rebuild, at most twice), `finish(self: Box<Self>, WorkEnd { Published, Superseded {
verdict }, NotCommitted { cause }, Rejected { cause }, ParkFull, Fault })`, answering its caller once; the owner owns each box
until `finish`. `Held` parks it within `MAXIMUM_PARKED` and `MAXIMUM_PARKED_BYTES`, else `ParkFull` (final). Each fence
update re-checks parked items in park order: `Invalidated` or `Departed` finishes `Superseded`, a remaining hold keeps it,
else it is ready; ready items run in park order in `Serving`, rebuilt from the published table and checked again at handoff
(re-parked at the front if held). A fault finishes all `Fault`. Entry: `EngineHandle::offer_work`.

## 8. Startup, shutdown and the host's exit

`OpenedStore::open(store: Box<dyn CommitStore>, wait)` spawns the committer thread, which runs `open` and then serves jobs; the
caller waits at most `wait`. `EngineHandle::start*` consume one `OpenedStore` (`with_clock(..)` for tests), and a failed start
drops, so closes, it. `stop(wait)` closes the lanes; the owner finishes a write answered within `wait` (else faults
`Deadline`); `Committer::close` joins within `COMMITTER_JOIN_MS` (else the thread is left to process exit, holding the lock).
**Dev `--engine-store <dir>`** (`dev-surfaces`). `run_serve`, after the shared path and `AppState` and **before `listen_all`**,
opens on `spawn_blocking` within `STORE_OPEN_DEADLINE_MS` (else `std::process::exit(73)`); `At` refuses
`EngineStartError::SavedTableUnsupported` (#1957); **one composition path (D8):** the started engine is stashed in `AppState`
(`stash_prestarted_engine`) and `engine::router` takes it (starting the scripted memory engine itself only when none was
stashed), so there is one owner, one check kit and one `set_engine`. A refusal returns `ServeError::Engine` before any
listener, stopping the shared path; `main.rs` uses `ServeError::exit_code()`: `Store(Locked)` 67, `Store(Unavailable)` 73,
`Store(Corrupt | Unsupported)` 69, `AuthorityLost` 70, other engine refusals 66, else 1. A file store has no script controls, so
`chaos commit` answers `NotAvailable`. **Exit:** in file mode a task watches `EngineHandle::ended()`; on `StoreFault`,
`FenceLost` or `Panicked` it records `HOST engine_ended`, waits up to `FAULT_FLUSH_MS` for the sink to confirm its records
(no outlet `pending` and `lag_ms` 0; it says so on the terminal when it could not, D9), once, through the one path that ends the process, and calls `std::process::exit` (69, 70, 69) without joining
the committer or tearing down. Ctrl-C runs `stop(SHUTDOWN_GRACE)` after the listeners stop; when `stop` times out, the owner's own terminal record (waited for, bounded) decides: a
fault it published ends the host 69 or 70, and only an owner that ended clean lets the interrupt's result stand (D4). Waiters got `StoreFault` first, so a woken handler may still write it; delivery is not guaranteed. A client seeing
`Unavailable` or a dropped connection resends the same id to the next process: over a head that landed the next process exits 66 (#1957), so the id is only resent after an `Empty` restart (nothing landed), or not at all; it starts `Empty` if nothing
landed: durable at most once (deduplication from `PipelineRecord` comes with #1957). In memory mode a fault ends only the engine.

## 9. Bounds, config, interfaces and events

**Bounds** (`engine/limits.rs`): checkpoint 256 MiB, 64 segments; reads: head and pins 4 KiB, manifest 64 KiB, segment 256 MiB;
recovery reads the head's manifest and segments (kept, at most 256 MiB), 4 pins (streamed, each digest once), 15 ancestor
manifests; sweep passes of 100,000 names, every 16 commits; 16 retained heads; 4 pins aged out after 10,000 generations;
claims 256 keys, 16 holds; parked 256 items, 64 MiB; control channel 1,024, the others `COMMAND_MAILBOX_CAPACITY`; 64 reads
per turn; open 120 s, join 5 s, fault flush 1 s. **Config:** `commit_deadline_ms` becomes `commit_alarm_ms` (10 s) and new
`commit_fault_ms` (120 s, under the placement `owner_lease` of 300 s); start refuses `EngineStartError::Config` unless
`0 < alarm < fault`. **Interfaces:** the changed and new public items are documented in rustdoc and listed in
`planning/built-interfaces.md` (the worker's entries are in the handoff). Removed: `Restored`, `CommitReceipt`, `CommitError`.
`chaos commit unavailable|refused|deadline [count]` keeps its grammar, now `NotCommitted`, `Rejected`, `Blocks`. **Events**
(one value, `audit.rs` line and `audit_fields.rs` record): `commit.applied` keeps `commit`, `revision`, `inputs`, `bytes`, `ms`
(handoff to answer), `policy`, +`generation`, `build_ms`; `commit.failed` (`inputs`, `cause`, `discarded_events`);
`commit.rejected` (`inputs`, `cause`); `commit.alarm` (`attempt`, `waited_ms`); `commit.fault` (`attempt`, `class`, `cause`);
`commit.late_answer` (`attempt`, `outcome`); `commit.superseded`, `commit.held`, `commit.park_full` (`operation`, `verdict` or
`keys`); `fence.update` (`update`, `key`, `value`); `store.opened` (`outcome`, `generation`, `durability`, `open_ms`);
`store.swept` (`deleted`, `kept`, `more`); `store.sweep_failed`, `store.chain_cut` (`cause`); `store.pin_expired`
(`generation`, `version`). `store.*` carry the head `generation` and no attempt. (`store.pinned` waits for S5, the first pin
caller.)

## 10. Test plan (built; each fails for the named defect)

- **Conformance** (`commit/conformance_tests.rs`) over the memory, scripted and file stores (`MemFs`, `RealFs`, `SimFs`): open
  empty; commit, drop, reopen, same head; a second open `Locked`, opening after a close; the first commit is the `Empty`
  parent and only that; `AuthorityLost` on a wrong `expected`; `Rejected` for another commit, an undecodable payload, no
  `engine`, too many segments, a bad name, a commit not above the head's; pin, `Unchanged`, `Refused`, capacity, an aged-out
  pin released after it left the retention, `load`, `NotRetained`. **`SimFs`** has durable and volatile layers; `crash()` keeps
  the volatile one (and what is still unsynced), `power_loss_variants()` the durable one plus each subset of the unsynced
  renames, creates and removes; numbered operations with `crash_at`/`fail_at`; a remove log.
- **Crash points:** every operation of O1-O5 and S1-S6, as a process crash and as every power-loss variant: the reopened head is
  the old or (from S5) the new one, complete, never `Corrupt`, and not older than what was acknowledged; a completed rename is
  seen by a restarted process and by some, not all, power losses; a `Committed` answer by all.
- **Compound recovery** (blocker): pins `{g5}` durable, g5 outside retention; the unpin renamed, crash before its sync; open;
  every power-loss variant reopens and g5 stays released (verified to fail with `PinTargetMissing` when O1's, O2's and O4's
  `sync_dir(store/)` are all removed).
- **Head check:** at S4 another well-formed head, a malformed head, no head, an injected read error give `AuthorityLost`,
  `Corrupt`, `Corrupt { HeadMissing }`, `Indeterminate { CheckHead }`, with nothing removed.
- **Sweep:** a swept digest committed again is rewritten (fails without eviction); an uncached corrupt file under a digest name
  is replaced at S2; a head replaced on disk makes sweep `AuthorityLost`, nothing removed; orphans beyond one pass and two
  passes clear them (cap lowered for the test); repeated `NotCommitted` with sweeps keeps the file count bounded. **Strict
  decode:** truncated head, duplicate key, unknown field, `format: 2`, over a read limit, generation and commit mismatch, a
  missing manifest, a changed manifest, a wrong or missing segment, unsorted or duplicate segment names, pins without a head,
  duplicate pins, a missing pin target: each its typed error.
- **Property** (seeded): 500 seeds of commits, pins, sweeps, injected faults, crashes and power losses; each reopen gives a
  complete head between the acknowledged generation and the attempts.
- **Owner** (`write_tests.rs`, `fence_tests.rs`, `machine_io_tests.rs`), with `BlockingStore` and a manual storage clock: 32
  reads during a held write are answered, the old commit shows until publication; `FENCE hold seat:2` during a held write
  applies at once (seat 2's view `Withheld`, seat 1's served), the write publishes, seat 2's reply is `Withheld` and seat 1's
  has its view, `clear` makes seat 2 readable with the attempt count unchanged, and its **receipt** (live and repeated through a
  real `machine_intent`) is withheld while held and answered from the kept turn after; likewise `revoke`; a pause withholds the
  TV; past the alarm a submit is `StoreUnavailable`, not admitted, and admitted when resent; the fault deadline faults with
  `Deadline` and a late answer is `commit.late_answer` with nothing published; `AuthorityLost`, `Corrupt`, `Indeterminate`, a
  landed commit whose answer was lost, and a committer panic each end the owner with their class and exit code; `stop` with a
  write answered in time is clean, with one not answered it faults. **`HeldWork` fake:** held on two keys, one cleared (stays),
  the other cleared after a commit: rebuilt once on the newer head; invalidated or departed while parked: `Superseded`; the 257th
  item or the byte bound: `ParkFull`; a moved safety profile: rebuilt against it (and given up after two); a fault: `Fault`.
- **Startup** (`tests/store_fault_exit.rs`, the built `df-table`): a join commits; the test writes a well-formed generation 2
  (a new engine segment at commit 2, its manifest with the old head as parent, its head) over the store; the next join ends the
  host with 70, the lock is free and generation 2 verifies; a garbage head exits 69 and a held lock 67, a restart over a valid
  head 66, none of them listening. `production_surface.rs`: `--engine-store` is `DevOnly`, and every dev address (the fence
  route included) is 404.
- **Cost gate** (`owner_latency/gate_tests.rs`, Linux, revision recorded): see section 13.

## 11. Not in F1

Table rebuild (#1957); world documents (F2); per-item recipients (S1); gameplay keys, durable pauses, emergency capacity (S3);
stamps (S4); production boot, the Start pin's caller and `store.pinned` (S5); PostgreSQL (#1841). The stall-past-deadline exit
is proved in-process only.

## 12. Changes to the frozen design (applied to `in-host-runner.md` by the F1 worker)

1. A1's `MayHaveLanded` and `reconcile` become definite outcomes plus a process exit (69; 70 on `AuthorityLost`); its alarm
   is `commit_alarm_ms`; admission waits during a write, refused retryable past the alarm.
2. R-order's pre-rename fence check is removed: a control served during a write applies at once to later handoffs and
   delivery; the write stands, its output filtered at delivery (`hosted-placement.md` 3.3); A5's "not yet past its second check
   fails `Fenced`" becomes "stands, withheld".
3. A1's file adapter keeps temporaries in their destination directory, verifies existing segments instead of trusting names,
   treats retained ancestors as history not needed to open, and stabilizes the recovered head and pins first.
4. A16's F1 delivery-filter hook is `publish` plus `DeliveryFilter` at every delivery; `restore()` is `open()` (+`Locked`,
   `NotRetained`); the Start pin gets a cap, an age limit and an idempotent unpin. **For S5:** the live `Starting` rollback pin
   must survive until `Active` or a durable abort supersedes it, so S5 re-pins it before its age limit.

## 13. Open for later slices and unperformed checks

- **S1:** the checkpoint document is built on the owner thread and its collections are materialized before the committer can
  enforce the byte cap (a streaming bound), `trace` scans `MAXIMUM_RECORDS_PER_HISTORY_ANSWER` records, and `HeldWork` has a fake
  producer that returns an unchanged table until S1's own.
- **Owed (`TODO(DEV-12)`):** HTTP-level decline and clarification receipts under hold and revoke, a maximum-size parked-claim run
  with a pending read (read, alarm and fault timing), a revision-identified production executable that rejects `--engine-store`
  and 404s the fence route, and a browser run of a TV and two phones through hold, retry with the original id and clear (the phone
  now keeps a request's `said` through the table's own refusal, `settles` in `app/seat.rs`; no browser run of it yet).
- **D11 and the cost gate:** `owner_latency/gate_tests.rs` is built (fresh root on `FileCommitStore`, 18 seats, 18 joins of
  distinct seats released by one barrier, every reply `Applied` and `Committed`, p95 input to reply at most 400 ms). A recording
  wrapper notes each checkpoint as it lands, and after `stop` only the final head is reopened and its payload checked; the
  per-reply loads and the 16-commit limit of the first design are gone (the retention window is the store's, not the test's). It
  runs on Linux and is ignored elsewhere; it passed on Windows with `--include-ignored` (fsync is a no-op there), and **the Linux
  run with its revision is owed**.
- **D12:** `committer.rs` and `limits.rs` no longer describe a deadline that fails the batch; the F1 outcomes are above.

## 14. Behavior fixed by the code review

- **Caches** of verified digests are per directory (`segments/`, `manifests/`): the same bytes may be both, and a hit in one never skips creating the file in the other.
- **O1** creates every missing level of the root and syncs the parent of each directory made, the current directory for a relative root.
- **S4** re-checks `poison` after the head read, before the rename; a poison after the rename has no effect.
- **Disk numbers** are never trusted: every `+ 1` on a generation is checked (a bad one is `Corrupt`, not a panic), and `validate` decodes the whole `CheckpointDocument`.
- **`load(g)`** reads only what it needs (the head, a pin, or a walk down from the head within the retention) and reports a missing or wrong file inside the retention as `Corrupt` with its own cause.
- **Pins:** the compare-and-set runs after the file is staged, at the rename. An age-out in doubt is `SweepOutcome::Indeterminate` (open fails; later the owner faults 69); a background sweep's `AuthorityLost` faults the owner at once (70). A sweep goes on past an entry it cannot remove and reports it (round 4: by a cursor).
- **Receipts:** the newest committed turn of an operation and seat wins over one the store refused. Every live output (`intent_view`, `Submit` replies including refusals) passes the delivery filter; a route that only fills an intent uses `observed` (machine and revision, not a view).
- **Fence state** is bounded (`MAXIMUM_FENCE_ENTRIES`; a full state answers `Stalled`), each pass applies at most `FENCE_UPDATES_PER_PASS` updates, parked items are re-checked whether waiting or ready, and a claim is checked again before a rebuild.
- **`Rejected` is final:** the operation id stays remembered as declined. A batch cut by a failed commit leaves its admitted-but-unserved inputs queued; their callers get the admitted submission with no turns, as a held owner gives.
- **Exit:** the host records the end through its own sink (the one `--telemetry` composes), installs the engine in `AppState` before any listener binds, keeps the watching task, and after `stop` checks how the engine ended, so the exit code does not depend on which task ran first. A panic of the store is flagged before its answer is dropped.
- **Round 2:** every control queued before an answer is drained before that answer's delivery (`drain_fences_fully`, also at each handoff). A withheld answer of an input that ran is `AppliedWithheld`; the phone path (`seat/table.rs act`) treats it as applied, a withheld seat breaks no other view (round 4 reads a held seat as it stands in the roster, the party and presence), and a held owner's admissions and the wire's own declines pass the filter too.
- **A sweep that ends the store** (another owner, or pins in doubt) is recorded by the committer (`sweep_end`), so a job waiting behind it faults 70 or 69 and not `LostAnswer`; `stop` timing out waits for the owner's terminal record.
- **S4** compares the whole decoded head (another commit under the same generation and manifest is `Corrupt`); a head of generation 0 is malformed; `load` and `pin` validate the whole checkpoint (a bad one is `Corrupt`, `PinCause::Corrupt`) and rule out a generation beyond the retention before reading anything.
- **Sweep** reports every failure inside `SweepReport` (`failure`, with the expiry and chain cut intact); round 4 replaces the retry set with a cursor (below).
- **Rejected:** the remembered turn is `CommitDisposition::Rejected` ("That cannot be saved.") and a wire retry answers `CheckpointRejected`; only the caller's own turns decide its answer. **Parked work** keeps arrival order and the claim of its last rebuild, and is finished `Stopped` when the owner stops. **Lanes** close by the handle's token, never by receiving; the fence cap charges exactly the entries an update adds and `apply` enforces it.
- **Round 3:** a phone whose seat is held is answered `AppliedWithheld` (HTTP 503) after its action's bookkeeping, never the ordinary success (`table::withheld_gate`); an action that did not settle keeps its operation id for the retry; paths that look at other seats treat a withheld seat as absent (`table::peek`) and skip it when seating. After a store fault is known nothing else is served first; shutdown joins the committer and reads its sweep end, so a final sweep that finds another owner is exit 70, and a stop that resolves to nothing is `TeardownIncomplete`. The last handoff re-parks on a new hold and rebuilds on a restamp; ready work runs one item a turn and re-parking respects the byte budget. A remembered operation is answered by the queue before the backoff speaks. A pin must name the checkpoint the chain has for its generation (one bounded read). FENCE rejects a key given twice; `stop` uses checked time.
- **Telemetry:** the fatal end is a structured record (`host.engine_ended`) through the host's sink, confirmed by outlet `pending` and lag; the open and sweep records are written before a saved head is refused. `EngineDump.slot` is the opaque `SlotPayload`, so no serialization type crosses the checkpoint API.
- **Round 4 (host and phone).** Every answer to a seat action, a stored one included, passes `delivery_gate` in `once` (`seat/routes.rs`): `AppliedWithheld` when the action did something, `Withheld` for a decline; `hello`, `join_status`, `rejoin` and `seat_guest` use `table::withheld_gate(engine, seat, applied)` and a withheld rejoin is never an ordinary Returning. The outcome is remembered before the answer is withheld. A held seat stays in the authoritative roster, the launched party and the presence sweep (`table::authoritative`, an unfiltered read through `EngineHandle::observed`); only its delivery is withheld.
- **Round 4 (store).** A panic anywhere in the committer thread, a sweep included, sets `panicked`, sends `StoreEvent::Panicked` and wakes the owner, which faults (69); shutdown reads `close()`'s result and the panic flag, so a stop that did not join, or whose committer panicked, is a fault and `stop` answers `Stopped::Faulted`. `stop` keeps the deadline of the first call (a wait too long to represent is no deadline). Events carry the generation of the head they were made at, and are audited before a fault is raised; a foreground `Corrupt` or `Indeterminate` keeps its step and cause in `commit.fault`. A known terminal answer drains no control, and the claim is checked again after the checkpoint is built, immediately before the handoff. One owner step (a parked item, a mutation or a batch) runs per turn, and reads are served between batches.
- **Round 4 (disk).** Pin recovery fails on `Corrupt` or `Unavailable` from the chain walk (only `NotRetained` skips it), reads each manifest once (a lookup cache) and each segment once while its buffer stays within one checkpoint's bytes, and refuses a pin made before its target generation. A sweep goes on from a per-directory cursor (`list` takes the name to go on after and answers in the directory's own order; round 6), so a page of entries that cannot be removed never hides the ones behind it and a name whose refusal clears is met again when the cursor wraps; the first failure of a sweep is the one reported, and an authority loss after a pin release keeps that release in its report (`SweepOutcome::AuthorityLost(report)`).
- **Round 4 (receipts).** `receipt` asks the queue first (`Receipt::Unfinished` while an operation is queued or in progress), then reads all retained turns (no 10,000 scan), and answers `Expired` only when no turn is kept; replay no longer reads the formatted `first_status`. An operation older than the retained turns is answered as expired, never run again (the queue refuses the duplicate).

## 15. Round 6 (code verdict 5)

- **A hold wins the race with a response.** `seat_view` and `hello` build their answer first and pass `gated` last (`seat/routes.rs`): a hold or revocation that landed during any await wins, for a success and a failure alike. `once` runs every answer, a stored one and an error included, through `delivered`, so a refusal cannot tell a withheld seat what the table holds. A held seat's phone is told `Withheld` or `AppliedWithheld` as before.
- **An operation is one request.** `table::act_as(engine, holder, seat, action, said)` keys the request by the holder's key hash, seat, action key and `said` at full width, and the id is a counter under the top bit (`Operations`, `seat/table.rs`): no hash, no 62-bit compression, no two requests share an id, and a replacement holder never finds an earlier holder's receipt. A bounded memory (`REMEMBERED_REQUESTS`) forgets the oldest request; asked again it is a new operation. An action with no `said` takes a fresh id. Lobby Leave mints a fresh id; it is safe to run again because `leave` reads whether the table still has the seat, under the seat book's lock, before it acts (Opus final pass: its retry is answered from the key's kept Leave, below).
- **Presence effects are per seat and given back.** `presence::sweep` does each seat's change on its own through unfiltered reads; one that cannot be done (held, revoked, busy, or a lobby Leave the table did not apply) is given back (`Presence::give_back`) and logged as `SEAT presence_retry`, so the next look finds it again and one seat never stops the others. A tap to leave that was not done is given back the same way.
- **The committer's own teardown** (dropping the adapter) is inside the unwind handler: a panic there sets `panicked`, and `close` marks a join that returned an error, so the stop is `Stopped::Faulted`.
- **Disk.** `RealFs::list` reads the directory lazily and stops at the page's end; the order is the directory's own and a cursor the directory no longer holds starts again at the first name. `load` asks the chain before a pin (a pin masks no damage), a pin whose target the chain holds under another manifest is `Corrupt`, recovery reads each manifest once, and an aged pin that cannot be released because the pins file cannot take another version is a reported failure, not silence. A sweep's indeterminate cause is carried into `commit.fault` (`step=sweep`).
- **Open (not done in round 6):** startup maps a fatal sweep outcome to `RestoreError` before the owner can audit the partial report; the Linux p95 run, the executable and browser evidence above, and a synchronized race test for the `seat_view` gate (the HTTP test proves the held answer, not an in-flight hold).

## 16. Opus final pass

- **A change of presence is consumed only with its effect.** The changes a sweep (or a tap to leave in play) takes from the presence book are held by `Taken`: each is consumed when its effect is done, given back at once when it fails, and given back as the holder drops when the request doing it is cut off at the player listener's deadline (its future dropped at an `.await`). Every effect reads the table first, so one given back after it partly ran is done once (`presence_tests`).
- **The key that holds the seat, at the action and at the answer.** A seat action checks that its key still holds the seat when it starts (after the presence work of `SeatCaller::of`); a lobby step checks it under the seat book's lock held across the table's submission, as every handoff of a seat holds it; `leave` checks it under its own lock. Every answer is given only to the key that still holds the seat (after the withheld check; a withheld answer says nothing); `seat_view` and `hello` likewise (`gated`). Kept answers are the key's that did them (`SeatTalk::{begin, remember}` take the holder), so another holder of the seat never meets one, also when an old request completes after a handoff (`seat/routes/holder_tests.rs`).
- **A Leave is confirmable by its caller.** The key that left keeps its kept Leave (`forget_seat` no longer drops kept answers); a repeat from a key the book no longer seats is answered that Leave (`SeatTalk::left_receipt`, through `delivered`: withheld while the seat is held), and anything else `unknown_key`.
- **A final rejection settles the phone.** `EngineError::CheckpointRejected` is `not_applied` at the seat layer (`seat/table.rs submit`): the phone settles it, so its next tap carries a new `said`, a new operation, never the rejected one answered again (`engine/batch_tests.rs`).
