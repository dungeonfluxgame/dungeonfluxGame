# F2. World truth in the checkpoint (slice design note)

Revision 1, 2026-11-30. Governs `planning/in-host-runner.md` A1 ("one store, one commit point"), A16's F2 row and the
F2 slice of Part C, under `planning/coding-style.md`. One worker: `crates/df-table-host`. Builds on F1 (`CommitStore`,
the committer, the owner's batch). #1957 (restore of a saved table) is open and not this slice.

## 1. What moved into the checkpoint

`WorldDocument` (`world/document.rs`) is the host truth of one campaign: the place and what the party did to it
(`WorldState`: designed place, town, visited, kept, quests, region, notes), the inventories and memory books by owner,
the gallery sidecars, the live state of each persona, and the names given. It is five content-addressed segments
(`world_inventory`, `world_memory`, `world_names`, `world_persona`, `world_place`; JSON, `schema 1`, unknown fields
refused) written with every checkpoint beside `engine`. A store written before F2 has none: that reads as an empty
world. `Checkpoint::validate` refuses a `world_*` segment that does not decode, so a `Committed` checkpoint still always
opens. The segments live in the campaign's store directory, so two campaigns on one data root share no name, persona
state or memory (#1938).

The typed modules keep their rules (`inventory::{apply_changes, transfer, purchase}`, `memory`, `store`, `persona::state`).
Their stores no longer read or write files: a reader takes `WorldBook::snapshot()`, a change is planned over a snapshot
and committed. The designer's `world/bible.json` stays a file (read fresh, never written by the host).

## 2. Decisions the design left open

1. **Plans run on the caller, the owner applies data.** A change is a `WorldDelta` (one write plus what the plan read);
   the owner never runs game logic or a caller's closure (no `'static` closures over route arguments, no rules on the
   owner thread). `apply` checks every expectation before it changes anything; a stale plan is `Conflict`, never half
   applied. Each store kind keeps its existing write lock around plan-and-commit, so two changes of this host never plan
   from one snapshot; the expectation is the defence for any other path, and the proof that two seats buying the last
   item cannot both succeed.
2. **One command, one group commit.** `Command::World` rides the mutation lane. The owner collects the world changes
   waiting behind the first (policy count and slice), applies them in order to a copy, writes ONE checkpoint, publishes
   to the book only after `Committed`, then answers each. Conflicts are answered at once and do not fail the others. A
   change that leaves the document as it is needs no commit. `NotCommitted` answers every change of the batch and the
   published world is as it was; the owner's backoff applies (`Busy`). Inputs and world changes are separate batches.
3. **The book is the only seam.** `WorldBook` is held by `AppState` (`world_book()`); `start_dev_engine` hands it to the
   owner (`Extras::with_world`) and the handle attaches it, adopting the document it held. An unattached book applies
   deltas in memory (tests, a host with no engine): no file is written either way.
4. **Errors are typed and replace the file errors.** `NotSaved { cause: WorldCommitError }` (and `StateNotSaved`)
   replace `StoreUnreadable/Invalid/Unwritable` and `State*`: `Conflict` is 409, `Busy`, `NotCommitted` and `Unavailable`
   are 503 (retry), `Rejected` is 500.
5. **Names.** `DF_NAMES_GIVEN` was a file the command line appended to, across runs and campaigns. It is now
   `GET|POST /dev/world/names` over the document; the generator's check reads the same set. `development/market-thread.sh`
   still exports the variable; nothing reads it (S18's to drop).
6. **Test seeding is parity.** `Running::write_asset("world/state.json" | "world/inventory/<o>.json" |
   "persona-state/<id>.json" | "world/memory/owners/<o>.json", json)` commits the document the old file held: the same
   JSON, because the typed documents are the same serde types. Tests that read those files read the snapshot and assert
   the files are not written.

## 3. Acceptance, as built

| Line | Evidence |
| --- | --- |
| A trade under crash injection is whole or absent for every reader | `engine/commit/world_tests.rs`: crash at every operation of two commits, process crash and every power loss: the head's world is the empty, the stocked or the traded world, never a mixture, within the acknowledged range. `engine/world_tests.rs`: four reader threads see only the two whole states across 40 committed trades; a write the store refuses leaves the snapshot empty. |
| Two seats buying the last item: one succeeds | `engine/world_tests.rs`: two planners from one snapshot, one `Ok`, one `Conflict`. `world/inventory` buys run under the inventory lock: the others plan from the new snapshot, where it is no longer stocked, and are refused `not_for_sale` (eight threads, one buyer). |
| Two campaigns on one data root share nothing (#1938) | `engine/commit/world_tests.rs`: two stores under one root hold their own names, persona state and memory. Host tests assert no `world/state.json`, `world/inventory`, `world/memory` or `persona-state` is written to the shared playground. |
| A1 cost gate | `owner_latency/world_gate_tests.rs` (Linux; run here with `--ignored`): 18 joins and 18 world changes at once on the real file store over a populated world. Windows run (NTFS fsync, 2026-11-30): inputs p95 30 ms, world changes p95 40 ms against the 400 ms budget. |
| Parity: same documents | `world/document_tests.rs` and the host shape tests: the inventory, book, sidecar and index are the JSON the files held. |

## 4. Round 2 (verdict `code1`): what changed

- **Durability is the owner's or nothing.** `WorldBook::new()` refuses every change `Unavailable`; only an
  attached owner (or the test-only `in_memory` book) takes one. The production host starts no engine yet, so its
  world changes are refused with a typed error until a production owner is composed (S-slices). Dev: `--engine-store`
  (the default of `development/playground.sh serve`).
- **Restore.** `Owner::new` over a saved head decodes the head's world segments into the book and continues from the
  head's commit id; `SavedTableUnsupported` is gone. The table itself still starts fresh (#1957's rest): its operation
  results and dedup memory are not rebuilt, so a repeat of an operation committed before a restart runs again.
- **Claims.** Seat changes (Buy, Bag use and drop) carry `EngineHandle::seat_claim` to the commit; the owner checks it when
  the batch is collected and again at the handoff (`Withheld`, nothing changed).
- **One snapshot** for the phone pages' bag, wares and shops (`bag_view_in`, `shop_view_in`, `inventory_in`).
- **Offers** stay open until the settlement is committed (`WORLD deal_kept` on a save that did not happen).
- **Quest completion and every payout are one delta** (`complete_and_pay`); a hero who cannot be paid refuses the
  whole (`payout_refused`). A gallery's counter and sidecar are one delta after the picture is stored, with stale-plan
  checks (`keep_gallery`).
- **Decoder:** all five segments or none; owner ids, `Inventory::check`, `MemoryBook::check`, owner-equals-key,
  persona id, indexes are checked at decode.
- **Name collision is the judge's:** `collides_with` is an id the judge was offered, checked in code; no text comparison.
- **World bible** is `PlaygroundFiles::world_bible` (`--world-bible`), the one configured place.
- **Growth:** names and sheets are bounded; the document is copy-on-write with cached encoded segments; a world past
  `MAXIMUM_WORLD_BYTES` refuses before any work.
- **Index shape:** the inventory and memory segments carry the old `index`.

## 5. Known gaps and owners

- **Table restore (#1957).** Only the world and the commit counter are restored.
- **Per-owner copy-on-write.** A memory or inventory change clones its whole part (all books, all inventories), not one
  owner's; fine at the gate's size, the optimization pass owns it.
- **Production owner.** None is composed in the production host; `run-gameplay.sh` launches the hosted demo server
  (`df-transport-fixture --gameplay-demo`), which has no `--engine-store`, so it cannot exercise the file-backed owner.
- **Linux gate.** The cost gate ran on Windows here; a Linux run is the coordinator's.
- **Live check (not done: subagents start no servers).** On the dev host (`development/playground.sh serve`): buy from
  two phones at once (one buys, one is refused), hold a seat then buy (refused, the TV unchanged), restart the host
  and see the bag, the quest board and the names unchanged, and open the Shop page while another phone buys.

## 6. Round 3: operations, status, and what a production owner needs

- **Operations.** A world-changing route carries an operation id (`transfer`: `operation`; the phone's Buy: `seat-<seat>-said-<said>`).
  The id and the first answer are in the same committed delta as the change (`operations` of the `world_inventory` segment,
  newest 4,096), so a repeat after a kill is answered and moves nothing. Quest completion and gallery keeps are single deltas
  and need no id; the HTTP routes other than transfer and the phone's Bag use/drop do not carry one yet.
- **Status.** A Buy the table could not save is `PagesErrorKind::StoreUnavailable`, HTTP 503 with `Retry-After: 2`; 409 stays
  for a purchase that does not stand.
- **Gallery** pictures are written as `<name>-pending-<n>.png` and renamed into place after the sidecar commit; a loser deletes its own.
- **Naming** refuses (`name_not_judged`, `name_taken`) instead of publishing on an invalid or exhausted judgement.
- **World bible** is the `world_bible` entry of `assets/playground/content.json` (or `--world-bible`).

**Composing a production owner (the next slice).** The production `df-table serve` starts no engine, so `WorldBook::new()`
refuses every change (`Unavailable`, 503 on the phone). It needs: (1) a campaign store directory in `ServeOptions` that is
not `dev-surfaces`-only, opened as `start_file_engine` does (`OpenedStore::open` off the async workers within
`STORE_OPEN_DEADLINE_MS`, a typed `ServeError::Engine` refusal, exit 66/67/69/70/73); (2) production adapters in place of
`start_dev_engine`'s `DevClock`, `DevNarrator`, `DevKnowledge`, `ChaosInterpreter` and scripted dice (`EngineHandle::start_with_extras`
takes them as `Adapters`); (3) `Extras::with_world(state.world_book().clone())`, `state.set_engine`, and the watch on `ended`
that exits the host; (4) the campaign scope: the store directory is `<table_data_root>/<campaign>/store/` and the persona
library the resident judge reads names from must be that campaign's, not the shared assets (#1938); (5) the production
surface allowlist (`development/production-routes.json`) naming which world routes exist (none today) and a
`production_surface` test that the dev-only `/dev/world/*` routes stay absent; (6) table restore (#1957's rest) so a restart
also finds the table. Until then the world is durable only on the dev host with `--engine-store`.

Round 4: every world-changing route needs an operation id (replay answers the first result; another body under the id is `operation_reused`); a lost commit answer is `unconfirmed`.

Round 5: a phone keeps an action's `said` after `store_unconfirmed`, so a retap is the same operation (one charge). A replay is answered from its receipt (the full response) before anything is read from now. An unconfirmed gallery save never deletes the picture (and the media library syncs the file before it names it). Set, compose, batch and a deal's settlement are keyed. A dropped receipt leaves an id digest (`forgotten`), so a late repeat is `operation_expired`, and `seq` stops below `u64::MAX`. A quest's notes commit in the acceptance or completion delta. A saved world with any place state needs the content manifest and bible at start.

Production owner (decision, round 6): the production host has no durable world owner, because the runner's production owner (S1, composed by S5) is not built and the dev engine's adapters are dev stubs that may not stand in. It STARTS and stays not ready (`Readiness::AwaitingRunner`): no play is admitted. Every world write is refused `Unavailable` (503) and nothing is acknowledged from memory (`world/book_tests.rs`). There is no refusal to start and no bypass feature; the owner is composed with S5 and the placement (`planning/in-host-runner.md` A18).

Round 6: a gallery's directory sync failure fails the add; a sheet is made under one lock (a repeat or a concurrent identical request gets the winner's result). The phone keeps an unsettled `said` in its session storage. A key issued before everything the world forgot is expired for good (`evicted_through`). The names a campaign has taken are its own. A configured bible that cannot be read stops the call that needs it (`content_unavailable`).
