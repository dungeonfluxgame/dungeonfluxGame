# In-host scenario runner: replacing `market-thread.sh`

Date: 2026-11-29
Status: design for #1856, attempt i1856-runner-design-a4, revised after round eight (the owner's
runner, hosted-placement and transport decisions of 2026-11-29 applied); no code written. Names
below are proposals until the slice that first carries them freezes them (A16) and lists them in
`planning/built-interfaces.md`.

Governs #1856 (engine-side runner), #1865 (host owns explore state) and #1899 (100-action replay),
and is the foundation every runner-relevant feature of #1918 attaches to (Part B). Read with
`planning/pre-combat-play.md` (owner decisions; its "The in-host runner" block is binding),
`planning/storage-architecture.md`, `planning/runtime-reliability.md`,
`planning/service-operations.md` ("Effect send boundary and uncertainty"),
`planning/hosted-placement.md` (the placed host, its Start handshake, paid-dispatch transport and
lifecycle), `planning/observability.md`, `planning/coding-style.md` ("Interface shape", section 7)
and `planning/built-interfaces.md`. From `planning/gameplay-engine-redesign.md` only: C.1 and K.6
(input, round-robin), D.1 and RES2/RES20 (a scene is a place and the group of seats in it), D.3
(status and resume), RES29/RES30 (projection).

## 0. Summary and how to read this

All play today is a 6,277-line bash script (`development/market-thread.sh`, working tree of
2026-11-29) that the host starts as a child process and that drives the host through `df-table dev`
verbs over the loopback dev API. The replacement is a per-campaign async task inside `df-table-host`
that proposes typed steps to the existing engine owner, which alone commits them.

- **Part A, foundation**, must be complete before any slice is built on it: the commit protocol,
  operation identity and recovery, one execution path, staging gates, safety ordering, audience,
  controls, groups, time, speech, packs, playout, Start, owned tasks, observability, contract
  freezing and parity.
- **Part B** maps every runner-relevant issue of milestone #1918 to the slice that delivers it and
  the Part A seam it attaches to. The detailed contract of each feature is written in that slice's
  design note before the slice is built, and judged then.
- **Part C** is the ordered list of slices, each with files, an entry-point acceptance test that
  uses only what it or an earlier slice installs, a parity check and its gate.

Line numbers below are of the working tree on 2026-11-29 and drift; function names are the anchor.

## 1. Inventory

### 1.1 The bash runner (`development/market-thread.sh`)

| Responsibility | Bash (function, line) | Host side today |
| --- | --- | --- |
| Launch: copy to `artifacts/tmp/scenario/runner.sh`, spawn under Git Bash, `DF_RUN_*` env, kill tree on stop | n/a | `seat/scenario.rs` (765 lines): `find_shell` 154, `launch` 599; boot refuses without bash when a scenario is named (`serve.rs:133-142`, `find_shell` call at 137) |
| New-day reset before any bag is read | none (the host does it before spawning bash) | `seat/scenario.rs`: `hero_looks` 507, `kit_for_day` 540, called with `world::clear_quests` from `launch` 613-630 |
| Parse beats: `grep '^@'` then one `case`; **unknown directives silently ignored** | 496-623 | none |
| Toolbar settings read/set | `run_setting` 243 | toolbar settings; a run never turns on a paid switch |
| Hero preparation: persona, kit sheet, opening plate; failure exits 3 | `roam_prepare_hero` 2419, `prepare_clean_tv` 2463, `prepare_hero_persona` 2478, `prepare_failed` 2498 | `look/studio`, `persona/generate.rs`, `persona/hero_look.rs`, `world/inventory*`, `locate/` |
| Names given across runs | `DF_NAMES_GIVEN` 660 | `persona/` name checks |
| Ask a seat and wait (60 s inbox slices) | `seat_ask` 1934, `seat_wait` 1958, `seat_line` 2001 | `seat/talk.rs` (`Table::ask` 193, `take_line` 487; memory only, "a host restart forgets it"); a party ask is answered by the first seat to answer |
| **Auto-first-card at a deadline** (`JOURNEY_ASK_SECONDS=600`, shop 900) | `seat_expired` 2008; constants 453-454; journey callers e.g. `journey_line` 4997 (deadline at 5006), `journey_check` 5026 (5036) | none. **Forbidden by the owner** (a timeout default is a defect) |
| Talk and casts taken at every pause, each its own turn | `seat_drain_talk` 2044, `seat_dwell` 2073, `seat_talk` 2098, `seat_cast` 2302 | `Table::talk_waiting`, `drop_talk` |
| **While a turn plays, talk and the open ask's answer share one queue** (`TALK_QUEUE`, max 1000, refused with a notice when full) and are played in arrival order after the turn; an answer for a closed ask is dropped with a log line; lines left at the day's end are dropped with a notice | `seat_drain_talk` 2052-2060, `seat_talk` 2129-2140, `seat_talk_flush` 2147, `seat_talk_drop` 2183 | none |
| Talk-page line: read by the intent judge with the page's person as addressee; a deed in it **is acted**, only `spoken` is said; addressee gone: the seat is told | `seat_talk_read` 2212, `seat_talk_spoken` 2260, `talk_gone` | `persona/intent.rs` (`IntentReply::gone`, about 1731) |
| Say and answer | `seat_say` 2344, `seat_answer` 2381, `seat_reply` 2396, `addressee` 840 | `persona/line.rs`, `persona/address.rs`, `persona/cli.rs` |
| Line cap `SAID_LINE_CHARS=4000` (asked again) | 382 | an input cap; kept as a typed limit |

The explore loop, `play_explore` 4369:

| Responsibility | Bash | Host side today |
| --- | --- | --- |
| **One seat only**: `SEATS=("$ROAM_PLAYER")` | 4380 | the host seats a party |
| Per turn: flush queued talk, drain talk, build cards, ask, length check, intent, dispatch, follow-ons | 4369-4452 | none |
| Cards from the scene | `explore_scene` 3038, `explore_cards` 3065, `explore_continue_card` 3098 | `persona/intent.rs::scene_of` 1671 |
| Intent (24 fields, `INTENT_FIELDS` 414) | `explore_intent` 3131 | `persona::intent` service: `Err` when unreached; `Intent::fallback()` (about 1759) when the judge answered three times and no reading stood |
| Dispatch by kind (move, look, talk, trade, act, ask, done, clarify, unreached offered back) | `explore_dispatch` 3985 | none |
| Follow-ons (up to two): a `depends` step after a failed step is skipped with a notice; **a failed move ends the rest**; an unreadable step is told | `explore_then` 4109, `explore_step_of` 4097 | `IntentAnswer.then` |
| **Each distinct spoken phrase voiced once per turn**; a later step with the same words says nothing, one with other words says them; a step with none is `[deed NN]`, unvoiced | `explore_say` 4144 (rule at 4138) | `check_spoken` and `speech_apart_from_deeds` (`persona/intent.rs` 1100, 1074) |
| Done confirms "End the roam?" | `explore_confirm_done` 4180 | none |
| Find on the plate, dedupe a region found twice | `explore_perceive` 4206, `explore_find` 4233, `explore_add_found` 4316, `explore_same_thing` 4328, `explore_where` 4355 | `locate/`, `world/region.rs` |
| Handlers | `explore_look` 3728, `explore_look_into` 3779, `explore_talk` 3789, `explore_trade` 3835, `explore_act` 3852 (reach loop `EXPLORE_REACH_STEPS=3`, 385), `explore_changes` 3932, `explore_narrate` 3359 | `persona/line*.rs`, `persona/check/`, `world/inventory/`, `persona/story_narrate.rs` |
| Movement | `explore_approach` 3411, `explore_way` 3534, `explore_revisit` 3586, `explore_enter` 3609, `explore_turn` 3315, `explore_pose` 3647 | `movement/{approach,cli,walk,transition}.rs` |

State bash holds (lost on restart): current place (`HERE_*` 420), approach (`APPROACH_*` 427), the
step made ahead (`AHEAD_*` 434, `explore_start_ahead` 3273, `explore_drop_ahead` 3228,
`explore_reap` 3236), door and thing states (`declare -A THING_STATE` 3631, set by
`explore_set_state` 3632; the entry check reads this array, not the host's thing notes), the ground
(`explore_carry_ground` 3688), visited places (`VISIT_*` 308-314), history (`HISTORY` 235, cut to
`EXPLORE_RECENT_CHARS=600` 379), the frame-watch child (`start_watch` 661, `watch_line` 681,
`explore_watch` 3179).

Waits: `HUNG=1800` (220), `EXPLORE_TEXT_WAIT=240`, `EXPLORE_STEP_WAIT=300`, `EXPLORE_MOVE_WAIT=600`
(387-389), `EXPLORE_POSE_WAIT=240` (393), `INSERT_SHOW_WAIT=90`, `INSERT_END_WAIT=60` (229-230),
`BOARD_SECONDS=40` (449), `ROAM_DWELL=6` (290), 1 s polling in `seat_dwell` and `wait_heard` 759.
Other scenarios: `play_flow` 1087 (beats threads and `@flow` storyteller), `play_roam` 2705 (the
painter's day, `free-roam.beats`), `play_journey` 5453 (town-to-tomb), `gauntlet_*` 5547-6201. The
bash audit lines (`[said NN]`, `[deed NN]`, `[talk NN]`) are parsed by no script in `development/`
(searched); they are not a contract.

### 1.2 The host today, as the foundation finds it

| Fact | Where |
| --- | --- |
| `CommitStore` is a port with only in-memory implementations (`MemoryCommitStore`, `ScriptedCommitStore`; `FailsButLands` models a timed-out write that landed). `restore()` returns `Option<Restored { last_attempt }>` only; the owner always builds a fresh table (`starting_world`) | `engine/commit.rs:107`, `:158`, `:248`; `engine/owner.rs:183`, `:195` |
| `Committer` writes on its own thread; the owner waits `recv_timeout(deadline)` and on timeout fails the batch while the worker keeps writing; a second write while one is stuck is `Unavailable` | `engine/committer.rs:44-54`, `:61-82` |
| A failed batch is declined `table_busy` and its operation ids released for resend; a late landing is therefore visible later | `engine/owner/save.rs:63`, `engine/owner/batch.rs:324` |
| The owner serves the queue in batches and runs the df-table pipeline (ADMIT, INTERPRET, apply) per input; INTERPRET is `JevInterpreter`, driven by `Handle::block_on` on the owner thread | `engine/owner/batch.rs:102-132`; `engine/jev.rs:237-266` |
| What reaches the engine today: lobby taps and seating (`seat/table.rs` via `machine_intent`) and dev/wire submits. **Phone lines do not**: `SeatAction::Answer`/`Talk` go to the in-memory `Table` inbox for the bash runner | `seat/routes.rs:797` (`say_line`), `seat/table.rs:53` |
| Phone actions are deduplicated in memory by `SeatTalk::begin/remember/finish` (`once`, `Doing`) | `seat/routes.rs:836-917`; `seat/talk.rs:317-362` |
| Bag, Roll, Buy, Cast write directly (`seat_pages::bag_act`, `answer_pending_roll`, `world::inventory::buy`, `cast`) | `seat/routes.rs:968`, `:971`, `:982`, `:987` |
| Inventory writes one file per owner then `index.json` in a loop with `put_back`; a process lock serializes writers, readers take none | `world/inventory/store.rs:145-190` (loop at 164, lock at 150) |
| `OwnerQueue`: one total order (`turn_seq` at serve), strict lanes (seat controls, engine, timers/results, player), round-robin by seat, controls bounded (`seat_controls_pending`, `controls_lane_length`; overflow is a stall), one free-text line per seat in progress (C.1), duplicates per sender and membership, a lease with `reap_expired` | `df-table/src/owner_queue.rs:1-48`, `:589-610` |
| The durable text-attempt protocol exists (dispatch marker before send, `Unknown` never resent), but the host's store is `MemoryAttemptStore` | `df-ai/src/text_attempts.rs:1-7`, `:496-520`; `text.rs:37`, `:494` |
| Judge keys are process counters, new per call and per retry | `persona/generate.rs:55` (`NEXT_OPERATION`), `persona/line_judges.rs:571` |
| Dice are drawn at use from the check kit | `persona/check/flow.rs:252` (`draw`) |
| No durable attempt for pictures or voice; the broker ledger is in-memory accounting ("decides nothing") | `imagegen.rs`, `speech.rs`; `broker/ledger.rs:1-9` |
| Media to phones only by signed links minted into answers | `player.rs` (`media_links::signed_media_file`, `sign_answers`) |
| Lobby Start commits, then `close_lobby`, then `start_scenario` | `seat/routes.rs:1209-1219` |
| The page report route is already `dev-surfaces` only | `playground.rs:767-768` |
| The phone page always fetches `FIXTURE_LIST` and builds unsigned `FIXTURE_FILE` URLs | `df-playground/src/app/assets.rs:48-89` |
| A phone action carries `said`, and `Answer` also `ask`, `to`, `thing`; the same `said` with another body is `said_changed`, an answer to a closed ask `stale_ask` | `df-playground/src/seat/wire.rs:483-508`; `seat/talk.rs:317-392` |
| The pipeline's ADMIT checks the seat, a stale view and the play state (`judge_play_input`) | `df-table/src/pipeline/admit.rs:65-118` |
| The Roll page has its own route (`PLAY_SEAT_ROLL`); Cast spends the slot and also queues a cast note for the runner | `persona/check/seat_roll.rs:219-222`; `seat/routes.rs:1073-1100` |
| The intent builder reads the active place and the shared listener ids | `persona/intent.rs:1671-1718` |
| The adventure catalog (`df-campaign`, schema `dungeonflux.adventures/1`) allows exactly eight entry keys, its `packs` manifest holds repository paths, `story-quests` is `drowned-archive.beats` (an `@flow` file) and `explore` has `seats` 1-1 | `df-campaign/src/catalog.rs:165-224`; `content/adventures.json` |
| The hosted effect port requires a committed Pending effect and a spend permit before `claim_dispatch` | `df-session/src/effects.rs:79-120` |
| The commit is over 90 percent of a turn (S1 owner-latency spike, decided 2026-11-02) | `engine/commit.rs:3`; `gameplay-engine-redesign.md:4575` |

# Part A. Foundation

Four shared rules carry most of what follows:

- **R-order.** The owner's serve order is the one total order. A commit's fences are checked once,
  when the owner hands it to `Committer`, against the fence state the owner updates atomically at
  every control (A7). A control served while a write is out applies at once to later handoffs and to
  every later delivery; the write stands, and its output is filtered against the fence state at
  each delivery (`hosted-placement.md` 3.3). A retried write is checked afresh.
- **R-step.** Every state change with a player-visible outcome is a runner **step**: plan, then the
  output gate (A5), then the commit. There is no owner-served shortcut.
- **R-wait.** A step that reaches a player wait first commits its continuation; from the moment an
  offer is visible it is never recomputed, and a changed fence at the answer ends the operation with
  its typed outcome.
- **R-doubt.** Any paid call whose send cannot be proved not to have happened is `Unknown`: never
  resent, its liability kept.

## A1. Commit protocol

**One store, one commit point.** `CommitStore` stays the single port. The host truth the runner
changes (places, thing states and notes, the ground, inventories, quests, names, persona state and
memory, run progress, receipts, the activation, attempt settlement state and the outbox) moves
**into the checkpoint document**. A converted store keeps its typed module, but its functions become
pure plans over the document, its files are no longer written, and its readers read the snapshot. A
store not yet converted cannot appear in a runner effect (A16).

**File adapter** (campaign root `<table_data_root>/<campaign>/store/`, `hosted-placement.md` 1.3,
#1938): immutable content-addressed **segments** (a name is only ever bound to bytes that hash to
it; an existing file is verified, not trusted), a **manifest** naming one commit's segments and its
parent's digest, and one **head** `{generation, commit, manifest}`. Every temporary is written in
its destination's directory. A commit (1) validates the checkpoint; (2) writes new segments, then
the manifest, each temporary, fsync, rename, then the directory's fsync; (3) checks the head is
still `expected` (the commit-point check; absence of a head matches only the empty parent); (4)
renames the head, the commit point; (5) answers `Committed` only after the store directory's
fsync. Commit never deletes. The PostgreSQL adapter (#1841) maps segments to rows and the head to a
revision row updated by compare-and-swap. `commit(checkpoint, expected)` is a compare-and-set: a
well-formed head that is not `expected` is `AuthorityLost` (the host exits `FenceLost`, 70).

**Outcomes.** `Committed`, `NotCommitted` (transient; the head was never renamed; the inputs may
retry), `Rejected` (the checkpoint can never be written) and, past the commit-point check, a write
whose outcome is unknown: `AuthorityLost`, `Corrupt` and `Indeterminate` fault the owner and the
host exits `FenceLost` (70) or `StoreFault` (69). There is no reconciliation: the next process opens
the durable head. The owner hands the checkpoint to the committer thread and **serves reads and
fence updates while the write is out**, nothing else; **nothing is shown as decided until it is
durable** (phones keep their actions, A2). Admission waits during a write and is refused retryable
(`StoreUnavailable`, not admitted) past `commit_alarm_ms`; a write not back by `commit_fault_ms`
faults the owner (69).

**Truth and delivery.** The owner swaps one `Arc<CommittedWorld>` after each committed outcome.
**Delivery is a filter applied when a frame, a media fetch, a model context or a history read is
built for one recipient**: an item is delivered only if the recipient is among its recipients with a
current membership (A6), no pause that followed its commit is still in force, its stamp is at the
current safety profile (A5), its moment is not X-carded (presentation only) and it is not
suppressed. Withheld truth never changes another observer's outcome because no step reads it: a held
seat's work waits before commit (A7), nothing is served while paused, a step reading a stale-stamped
fact waits for its recheck, and a suppressed fact is absent to every later read.

**Open.** `open() -> Result<Opened { Empty | At { head }, durability, sweep }, RestoreError {
Locked | Corrupt { cause } | Unsupported { format } | Unavailable { cause } | NotRetained |
AuthorityLost }>`. `Empty` is "no head"; `Corrupt` refuses to open the campaign. Open verifies the
visible head and pins, **makes them and every file they name durable (fsync) before it removes
anything**, and only then sweeps what neither names; retained ancestors are history and are never
needed to open. The file adapter does not survive the loss of an acknowledged head (disk loss);
PostgreSQL is the answer. Segments outside the last `MAXIMUM_RETAINED_HEADS` heads and the pins are
swept. The Start pin (A13) is capped (`MAXIMUM_PINS`), ages out after
`MAXIMUM_PIN_AGE_GENERATIONS` unless S5 re-pins it, and its unpin is idempotent.

**Conformance suite** (memory, scripted, file, later PostgreSQL): crash at every operation of open and
commit, as a process crash and as a power loss (every combination of the unsynced renames, creates
and removes); failed fsync; answer lost; worker late, landed and not; a control during a write
(applied at once, the write standing, its output withheld at delivery); unexpected head; lost lock;
corrupt; empty; a write in a pause delivered only after resume. Each asserts that nothing is read before its head, a batch reported
failed never appears and an indeterminate state delivers nothing new.

**Cost gate.** On the `owner_latency` harness with eighteen concurrent inputs (the S1 decision's
workload, `engine/commit.rs:3`), p95 input-to-durable-commit must stay within the 400 ms budget; a
miss fails F1, F2 or S1, whichever adds the cost.

## A2. Operation identity, admission, paid calls and recovery

**Identity.** `RunOpId { campaign, run_generation, step: StepId, stage, ordinal, try }`; `StepId` is
the phone operation (seat, membership, device epoch, lane, `said`) or an engine-minted id, plus the
step's index; `ordinal` numbers repeated calls of one stage in program order; `try` numbers attempts
inside `judge_until_valid`. `effect_id = OpKey::of(RunOpId)` replaces the counters at
`generate.rs:55`, `line_judges.rs:571` and the engine interpreter key. A private operation, an
X-card and a safety addition are keyed by the run-keyed surrogate `private_op` from S1 on, so no
downstream record carries the seat (A15).

**Phone ids** (client change in S1; today the phone draws random ids and settles on any answer,
`df-playground/src/app/seat.rs:620-690`). One tab owns a seat; a new tab or device raises
`device_epoch`, and the old one is refused `device_replaced`. Lanes: `line`, `continuation`,
`action`, `control` and `safety` (X-card, End: never behind another lane). Per `(device_epoch,
lane)` the phone draws `said` from a counter at send time and sends one action per lane at a time.
The server checks the position first (`said = max_admitted + 1`, or a remembered id), then the class
checks (A3):

| Answer | Id | The phone |
| --- | --- | --- |
| admitted | consumed | keeps the action until its terminal receipt is in its view |
| retryable (`paused`, `busy`, `starting`, `membership_unconfirmed`, `rate_limited`, a stall) | not consumed | resends the same id and body later |
| final (a class check failed at the right position) | consumed, refusal receipt | settles the draft, shows why |
| `said_conflict` (a remembered id with another body) | the original record is untouched | draws the next id for the new body |
| `said_expired`, `device_replaced` | - | settles the draft; the view shows what the seat's operations came to |

`said_floor` per `(membership, device_epoch, lane)`: every consumed id at or below it is finished;
only receipts at or below it are evicted, so a resend there without a record is `said_expired` and
never runs again. When a new `device_epoch` is admitted the old one's lanes close, and its receipts
are evicted once the new device's first view has shown them.

**Durable admission and continuation.** Serving an action parks it (A3) and **in the same commit**
writes `InFlight { op, payload, payload_digest, group, membership_revision, continuation }`; the
runner is told only after that commit. Parked operations are exempt from the queue lease
(`OwnerQueue::park`, `owner_queue.rs:40-46`). Under R-wait the continuation (validated plan, step
index, decided answers, staged effects, the visible offer, its read fences) is committed before an
offer is shown; boot resumes from it. An answer to a parked operation's own offer is sent on the
`continuation` lane naming that operation, so it is never blocked by the operation it answers.

**Paid calls.** One `effect_id` per call. Before it the runner commits `PendingEffect { effect_id,
purpose, scope: Lobby | Run, max_units, request }` with the exact request bytes. Then one transition
table, bound to the effect authority (`EffectRepository`, `df-session/src/effects.rs:79-115`; the
dev file store plays it locally):

| Event | Local attempt `(effect_id, attempt_no)` | Next |
| --- | --- | --- |
| before the claim | `Dispatching` | claim `{effect_id, attempt, purpose, max_units, request_digest, scope, fence}` |
| claim refused (`CreditSpent`, `NotFunded`, `ProviderCircuitOpen`, ...) | `Refused` | typed outcome to the stage (decision: offered back; cosmetic: fallback); no liability |
| claim reply lost | `Dispatching` | `dispatch_inspect { effect_id }` (`hosted-placement.md` 5.2): `Claimed { permit }` resumes at the send check; `Unclaimed` claims again with the same attempt (a claim is idempotent and nothing can have been sent without a permit) |
| send check fails (permit expired, lease margin, revocation or fence loss, paused, old generation) | `Cancelled { proved_unsent }` reported | the same effect is claimed again with `attempt_no + 1` **only after the authority acknowledges the report** |
| sent; the stage deadline passes or the process is lost before a result | `Dispatching` | R-doubt: `Unknown`; a later result for it is recorded for accounting only |
| sent, result stored | `Settled`, `Candidate`, `Rejected` or `Failed` with any billed usage | settlement `Settled { units }` or `Failed` |

The process holding the claim's fence is the only sender; after a takeover every `Dispatching`
without a result is `Unknown`. Settlement reports are derived from the attempt records (`Unreported
| Reported { seq } | Acknowledged`) and re-reported at boot. Recovery of a call: `Settled` reused;
`Candidate` validated again, then used or counted as that `try`'s refusal; `Rejected` is that try's
refusal; a request digest that differs is `RecoveryMismatch`. `broker/ledger.rs` stays accounting.

**Generated media.** One resource identity per generated item (`effect_id`), one in-flight, cache
and retry authority. The coding-style choke point names `Hub` (`df-rpc-bridge`), which the host does
not link; the host's `media_library` takes that role for the runner (4.2 records the choice for the
coordinator). A media attempt becomes `Settled` only after its bytes are stored content-addressed in
the campaign root with their digest and audience; a settled item whose bytes are missing at wake is
`MissingBytes`: the cosmetic fallback, never a second paid call under that effect.

**Dice.** The run's 256-bit `dice_seed` is committed in its activation (A13), server-private; a die
is `HMAC-SHA256(dice_seed, RunOpId ‖ die index)` mapped by rejection sampling
(`DiceSource::for_op`), taken by the check kit (`flow.rs:252`) and the engine dice port. A reroll
(#1901) is a new `ordinal`.

**Terminal receipts.** Every parked operation ends with one committed `StepReceipt`: `Applied {
steps }`, `OfferedBack { Unreached | Unknown | RecoveryMismatch | AskClosed | Blocked | CreditSpent
}` (the line back, "Send it again"), `Clarified { addressee_gone }`, `Refused { reason }`, `Dropped
{ SafetyLine | SafetyUnreached }`, `Superseded { XCard | End | Leave | Revoked | StaleRead }`. Media
progress never delays it. "Send it again" is a new effect by the owner's decision.

## A3. One execution path

**Admission.** For a host-runner table every phone action goes to the engine `OwnerQueue` after A2's
position check and the class checks below; at serve the owner runs the pipeline's ADMIT stage (seat,
stale view, `judge_play_input`), exposed by `df-table` for this path, and nothing after it.

| Class | Checks |
| --- | --- |
| play actions | seat key and `device_epoch` current; membership current (A7); the seat plays a hero; the line cap |
| `XCard` | any seat with a membership in the session, also away or left and reserved |
| `Leave`, `Return` | the seat itself, also while away |
| `Roll` | the current `PendingRoll.holder` (the seat, or the host after a transfer) |
| host controls, `Ruling` | the host or acting host at serve |

Every play action is parked and becomes runner work (R-step): `Answer` and `Talk`
(`RunnerWork::Line`), `PLAY_SEAT_ROLL` checks, `Bag`, `Buy`, `Note`, `ShowClue`, `CloseClue`, `Cast`
(the slot is reserved at serve and spent by the step that resolves the cast), Map taps, loot claims
(`RunnerWork::Typed` with validated ids, no intent judge). `PLAY_SEAT_TRANSCRIBE` is a paid effect
outside a step (its retry identity is S1's note). Controls are A7's.

**Lines.** An `Answer` names the ask the phone shows and, for a card, its thing; the thing must be
one of that ask's issued cards and the ask the seat's open ask at serve, else `OfferedBack {
AskClosed }` with "that moment has passed" and the line back (owner). The scenario owner interprets
the line once with `persona::intent` (async, keyed by `RunOpId`, from the snapshot and the seat's
place). The ask, the card and the addressee are in `Fences.reads`: at commit a closed ask still ends
`OfferedBack { AskClosed }` and an addressee who left `Clarified { addressee_gone }`.
`JevInterpreter` and its `block_on` are not used for runner tables.

**Re-entry.** `Command::RunnerStep(StepCommit)` to the owner, which applies the effects through the
converted plans and commits under R-order; the terminal step `finish`es the queue operation. The old
apply path never runs. For runner tables `seat_action` bypasses `once`/`SeatTalk` (deleted at
cutover).

**Rulings and overrides** (principles 1 and 2). Where the rules are silent the narrator's ruling is
staged through `df_rules::current_responses::prepare_current_response` (its host-ruling path) and
recorded `Ruling { key, choice, op }` in the campaign, so the same key is applied the same way later
(replay reads the record, never asks again). A game decision about more than one player's hero (a
contested loot claim) is recorded `Decision { id, choice }` and the host's `Override { decision,
choice }` control replaces it until that group's next step commits; both have receipts.

## A4. Staging gates and promotion

`runner` per adventure is `bash`, `host_dev` or `host` (catalog field, A11); `bash` and `host_dev`
exist only with `dev-surfaces`, and a production build and the hosted service admit only `host`.
Every slice before a flip ships behind `host_dev`. **One gate for every flip** (S14-S17): F1-F6,
S1-S13 and the placement slices of A18 accepted; the adventure's own slices and parity pass; a
**release candidate built with that adventure's final catalog entry** (`runner: host`, final seats)
is placed and passes an independent phone-driven run of the adventure (ADR 0005) and the picture
gate (A12); release admission then promotes **that candidate's exact `release.json` and bytes**, and
the promotion test compares every digest with the reviewed run's.

## A5. Safety and the output gate (#1907, #1908)

**Profile.** Lines and veils come from Play now in the descriptor (`safety_profile`) and in every
heartbeat answer, which carries a newer profile when the portal has one (`hosted-placement.md` 2.3);
private additions from the phone (`SeatAction::SafetyAdd`, private lane). Each change raises
`safety_profile_revision`. Players' typed words are never filtered (owner).

**The output gate** is one closed-schema Jev call per candidate (`runner/gate.rs`), for every step's
typed outcome summary, every generated text (NPC reply, narration, reframe, recap, callback), every
scheduled effect's outcome (A9) and every generated image: input the candidate, the profile (read
inside the call from the seat-private store) and the ids of the facts its audience may know (A6);
output `{verdict: ok | veil | line, matched: [entry ids], discloses: [fact ids], spoken_deed:
[span]}`, validated against the supplied ids. It runs before commit and before delivery. A candidate
that discloses a fact outside its audience's allowed set, puts deed words inside a character's
`spoken`, or cites a backstory claim as a fact (#1930) is refused and asked again (a new `try`);
after the tries it is dropped to the host's fixed neutral line. Only entry ids are logged, never
whose.

**Verdicts.** `line`: effects not committed, `Dropped { SafetyLine }`, the neutral beat, the phone
told the moment was skipped. `veil`: effects commit with a reframed description, itself gated; every
projection shows only the reframe. **Unreached** (any gate call): retried exactly once, then dropped
with the neutral beat. Mechanical outcomes are shown by fixed templates over names stamped at
preparation, and pass the gate as typed summaries like any step.

**A profile change** makes older stamps stale; delivery withholds every stale-stamped item (A1)
until it is checked again, and a fact newly judged `line` gets a committed `Suppressed`.

**X-card: presentation first, storage after.** It arrives on the phone's `safety` lane and the
owner's reserved control capacity (A14), so nothing ahead of it can hold it back. On serve, in
memory and before any storage: the moment of the TV and of the seat's own group is marked X-carded
in the delivery filter and the fence state (R-order: a write of that moment in flight stands,
and its output is withheld at delivery), its grants are revoked, and every display gets `Stop { moment }` in its next
frame (the page stops audio and drops buffered clips; frames carry a rising `frame_seq`, and an
older long-poll response arriving after `Stop` is discarded). Its record joins the next commit;
committed steps stay (owner); the narrator reframes through the gate. **Crash rule:** history of a
moment is readable only once the moment closes normally, and playout is never durable, so a crash
before the record leaves the moment withheld and nothing of it replayed; the phone resends the
X-card. Its events carry a table-scoped control id. On runner tables the phone's `SafetyCard` maps
to `XCard` (the engine maps it to Pause today, `machine_io.rs:225`).

## A6. Audience, knowledge and model context

```
Audience  = Table | Phones | Group(GroupId) | Seats(SeatSet) | Host | Join
Recipient = Seat(seat) | Display(display)        // Table and Group include the Display
Knowers   = { seats: SeatSet, npcs: NpcSet }
Observer  = Narrator(Audience) | Npc { npc, audience } | Judge { kind, seat } | Gate
```

- **One visibility rule.** A fact is usable for an observer only if it is public or **every party
  the observer stands for is a knower**: for `Narrator(a)` every recipient of `a`; for `Npc { npc, a
  }` the NPC itself **and** every recipient of `a`; for `Judge { kind, seat }` that seat. A
  `Display` is never a knower of a private fact, so the TV never receives one, even at a one-seat
  table. Model contexts (`ModelContext::for(observer)`) are built only from usable facts plus typed
  slots (table settings, A9; the backstory as a flavour-only slot, #1930); party chat (`Phones`) has
  no accessor.
- **Belief and discovery.** Each observer's projections and judge facts come from its belief view
  (unwitnessed changes at its last known version). An action that depends on an unwitnessed change
  resolves on the truth as a `Discovery` whose recipients are bound **before wording** to the
  discovering seat alone; it is worded for `Seats{that seat}`.
- **Per recipient.** Each recipient has its own projection revision and grant set, raised only when
  its own projection changes; history binds its recipients at publication.
- **Private lane.** Whispers, secret roll answers, safety additions and party chat take no turn slot
  and never touch `next_group`, the TV plan or queue positions; they have their own bounded mailbox
  (served after the public one) and provider slots (`PRIVATE_PROVIDER_SLOTS`), and a private command
  is committed only with a public one or when no public command waits. The one permitted shared
  consequence is credit spent (the host's meter, a `Credit` pause).
- **Media.** `MediaGrant { asset, recipients, membership_revision, moment_id, profile_revision,
  expires }`; links are self-authenticating (`hosted-placement.md` 3.3: the signature covers `{file,
  expiry, credential id, credential epoch}`) and the route checks the grant at every fetch.
- **Paired test.** Controlled clock, scripted store latency `L`, ample credit, one-seat and
  three-seat tables: a private act nobody witnesses leaves every other recipient's events, frames,
  revisions, playout order, positions, prompts and grants equal and public times within `L`; a later
  discovery changes only the discovering seat.

## A7. Controls

**Lane and authority.** The existing `OwnerQueue` seat-controls lane, extended, ordered by
`turn_seq`; production bounds from `service-operations.md` ("Control queue 128 frames"), not the
development defaults (`df-table/src/limits.rs:57-77`), with **reserved capacity for `XCard` and
`End`** that no other control can take (A14). Kinds: `Start`, `Pause`, `Resume`, `End`, `XCard`,
`Leave`, `Return`, `ApproveJoin`, `Roll`, `RollTransfer`, `ContinueOnText`, `EndStub`, `SkipRecap`,
`Ruling`, `Override`. Engine inputs (engine lane): the display link, phones away, host away, the
portal's credit and membership answers and silence, drain intents, store events. Who may send each
is A3's table; a host control whose sender lost the authority before serve is `not_host`.
`HostChange` comes only from the presence monitor (host away 3 min: the longest-seated present
player). Every control that changes what may be committed updates the fence state at once (R-order).

**Fences.** `StepCommit` carries `Fences { run_generation, group_revision, scene_revision,
safety_profile_revision, seats: [(seat, membership_revision)], host_revision, reads }`.

**Membership.** The portal's snapshot arrives by `POST /control/revoke` and every heartbeat answer
(`hosted-placement.md` 3.3); a revoked seat's parked operations end `Superseded { Revoked }`.
**Portal silence (owner):** after 120 s without a valid portal answer every signed-in seat is held
(play actions `membership_unconfirmed`, parked work waits before commit, nothing private delivered);
guests play on.

**Pause causes** (#1920, owner), durable and restored at boot:

| Cause | Set by | Cleared by |
| --- | --- | --- |
| `Host` | host Pause | host Resume |
| `TvLost` | display link lost 30 s | the display back, by itself |
| `AllAway` | every phone away 5 min | a phone back, then the host's Resume |
| `Credit` | the portal's credit signal `spent` | the host's top-up or continue-on-text |
| `StoreUnavailable` | A1, or the owner lease past its margin | the store answering, the lease renewed |

`low` warns the host only. **While paused** play actions get `paused` (retryable); XCard, Leave,
Return, End and Resume are served; no new claim or send starts; calls already sent finish and their
results are held; a write that lands is delivered at resume; playout freezes, music fades to the
ambient bed and stops after 10 minutes, the cut line replays from its start; holds and the day clock
freeze. **Continue on text** clears `Credit` and sets `media_mode = text`; a text claim refused
`CreditSpent` ends `OfferedBack { CreditSpent }` with a notice to the host.

**Rolls.** A tap served before `Pause` commits `RollTapped { check_op, turn_seq }`; one during a
pause is `paused`. `RollTransfer { op, to: Host | Withdrawn }` commits `PendingRoll { holder }`.

**Departure.** An explicit `Leave` closes the seat's open ask, ends its waiting actions `Superseded
{ Leave }`, lets its playing operation finish the current step, and gives its pending roll to the
host's choice (#1900); the hero is written out (#1922). **Ten minutes away** writes the hero out but
**ends nothing that waits on the player**: the open ask and pending roll stay (the host may still
`RollTransfer`), and `Return` resumes them. A player's `Done` passes the turn; only the host's End
ends a session (AD-8).

**Lifecycle precedence.** One open lifecycle at a time: Start or Continue (A13), End, drain.

- **End** is allowed only when the activation is `Active` (also while paused); during a Start or
  Continue handshake the host's End aborts the handshake (A13 abort) and the lobby stays open. One
  commit sets `Ending { cause }` and raises `run_generation` (staged and held work fails its fence);
  the wrap-up runs under the new generation (the one claim allowed while paused; a refused claim
  uses the pack's fixed closing words); one commit writes `Ended { cause }`, `credentials_closed`
  and the outbox entry `ended`; the host exits after the acknowledgement or `ended_ack_deadline`.
  Boot with `Ending` finishes the wrap-up; boot with `Ended` sends an unacknowledged `ended`. A host
  lost after `Ended` is found by the portal as a lost unit with an active session: the next process
  on that root sends `ended`, or the abandon sweeper ends the session.
- **Drain** (`POST /control/drain { intent_id, intent: idle | restart | cancel | abandon }`,
  `hosted-placement.md` 6.2, 6.5): an idle drain is answered `drain_refused { phone_returned }` if a
  phone was seen within `idle_release_after`. During a handshake it first aborts the handshake
  (A13). Then one commit writes `Drained { intent_id, intent }` with the standing causes and the
  outbox entry `ended { intent_id, outcome: <intent> }`; the outcome `restart` re-places the table
  on the same root at once, `idle` sleeps it; the activation stays `Active` for both. A woken
  process clears `Drained` and comes up paused.

**Combat stub (#1890, owner).** A step that starts a fight commits `HandOff::CombatStub { stub,
place, heroes, foes }` (its rolls and damage stay). Only those heroes are blocked: their seats are
skipped in the ring, their play actions end `OfferedBack { Blocked }`, their roll taps wait;
everyone else plays on. The host's `EndStub` releases them.

## A8. Groups and turns (#1868, #1925)

**A group is the seats whose heroes are at one place** (redesign D.1, RES2); `GroupId` exists from
S1 and place facts are keyed by place. Durable turn state in `RunProgress`: members, open asks,
pending rolls, pass-over order, the TV holder, blocks, parked operations with their continuations.
The player lane becomes one round-robin ring per group; a group's next new line is not served while
one of its operations is parked (continuations still are). Position is `OwnerQueue::position`.

**Operation states.** `Ready` (its next stage can start), `Working` (a call in flight), `Waiting`
(on a player, R-wait), `Done`. A group is **runnable** if it has a `Ready` operation, or no parked
operation and a queued new line. In a merged slot `Waiting` operations are skipped and the others
step in park order.

**The TV.** The acting group keeps the TV for its current step, through `Working`, until the step
commits and its required playout ends (A12). Then, if it is not runnable and another group is, the
TV passes (or at once if nothing was in flight); a remaining follow-on waits parked for its group's
next turn; the open ask stays open. Otherwise `next_group` is round-robin over runnable groups.
Nothing of a group is shown or voiced until it holds the TV.

**Destinations.** A waiting `Talk` follows its seat to its new group's ring; a waiting `Answer` to
an old group's ask is `OfferedBack { AskClosed }`; a parked operation whose seat changes group
continues in the new group's slot; on merge each seat's open ask stays until the merged group's next
step boundary, where one party ask replaces those unanswered; `group_revision` rises on every
change.

**Pass-over.** 30 s at the head of its ring with an open ask and no line moves the seat to the back;
the ask stays open and nothing is answered.

**Changed reads.** Before an offer is visible: a changed read that removes eligibility ends the
operation with its typed outcome before any paid call; otherwise a changed `ruled` object is
recomputed once with the same answers and dice, and a changed `judged` object judged once more (new
`ordinal`). After an offer is visible, R-wait applies.

## A9. Time, scheduled effects and table settings

A step's outcome carries `time_cost`. **A clock advance is an engine-minted step** (A2): it computes
the effects due within the advance on the facts at firing time, ordered by due minute, then kind
(interruptions, hazards, benefits, ambient), then `scheduled_id`; an interruption cancels the
benefits of the activity it interrupts that are due after it; each outcome passes the output gate as
a stage of that step (its `PendingEffect` and continuation make it resumable after a crash); one
final commit advances the clock and records each `Fired { scheduled_id }` under R-order. Movement,
hazards, rests and downtime use it. Judges receive `ClockInputs { minute_of_day, light, conditions
}`. `TableSettings` (session zero: tone, language, narration length, voices; #1933, #1950, #1932) is
versioned; its revision is in every `ModelContext` and in the `judged` reads of a step whose text
depends on it.

## A10. Speech: `Voicing`

The speech port takes only a `Voicing`:

| Origin | Boundary |
| --- | --- |
| `Player { op, intent, line }` | The intent schema gives each step `spoken` and, for a deed kind (move, look, act, trade), the deed's `words`, both as located spans of the line. Validation refuses the reading (and the judge is asked again) when a deed step has no or an unlocatable span, when a `spoken` span is not in the line (`check_spoken`), or when it overlaps any deed span (replacing the whole-string test of `speech_apart_from_deeds`, `intent.rs:1074`). Each distinct phrase once per turn. No `spoken`: no player voicing, `[deed NN]`, the deed is still applied |
| `Npc { persona, reply_op }` | the gated reply's `spoken` only (A5: deed words in it are refused), in the character's voice |
| `Narration { op }` | gated narrator text (generated, or authored `@dm`), only in the narrator's voice, never a character voice or bubble; voiced when the narration-voice switch is on (on by default hosted) |

Pack prompts (`@stop`, `@talk`, `@check`, `@ask`) are shown, never voiced. `[said NN]` is for voiced
player speech (#1878). Tests count speech-port calls by origin and assert the applied action.

## A11. Packs, the catalog and the beats parser

**Pack**: an installed directory `<release>/packs/<pack>/<content_revision>/` with a manifest
`{pack, beats, assets: {id -> (relative path, size, sha256)}}`; `content_revision` is the SHA-256 of
the canonical manifest bytes (entries sorted, the beats file listed with its digest). Paths are
relative, normalized, without `..`, absolute parts or symlinks; every file is digest-checked at
load, and the release directory is read-only, so later reads go to the verified files without
keeping them in memory. A campaign is pinned to the revision it started with; a release carries
every revision a continuable campaign is pinned to (F5's note); a missing one is the typed refusal
`pack_revision_missing`.

**The pack builder** (`scenario pack <beats> <out>`) copies a checkout beats file and the files it
names into a pack, rewriting file operands to asset ids in the pack copy only; the checkout beats
keep their paths, so bash is unchanged until cutover. `scenario check <pack-dir>` verifies an
installed pack. The parser refuses unknown directives, wrong field counts and duplicate single-value
directives with line numbers; another mode's directive is a warning. Mode precedence: `@journey` >
`@explore on` > `@flow` > `@roam` with moves. Keeper threads and `@gauntlet` are `DevOnly`.

**Catalog** (`df-campaign/src/catalog.rs`): schema `dungeonflux.adventures/2` adds `runner` and
changes `packs` from repository paths to pack ids with their `content_revision`;
`content/adventures.json` is migrated in the same slice and `/1` refused after it. The hosted
service admits only `runner: host`. The module's "section 2.8" reference points to A11.

| Catalog id | Beats | Pack contents |
| --- | --- | --- |
| `explore` (#1899) | `explore.beats` | `explore.music.json`; `seats` raised for the party in its candidate |
| `painters-day` (#1898) | `free-roam.beats` | `danny.inventory.json`, `free-roam.music.json` |
| `town-to-tomb` (#1897) | `town-to-tomb.beats` | `town-to-tomb.story.json`; `@journey_ask_seconds` and `@journey_shop_seconds` (lines 17-19) removed from the checkout file and refused ("asks never expire") |
| `story-quests` (#1894) | `drowned-archive.beats` (`@flow scriptorium`, owner) | the three `@place` pictures with their layouts; the plot of `persona story plot`; `persona story apply` becomes session-zero preparation |

## A12. Playout, presentation and pictures (#1866, #1867, #1910, #1951)

**Transport at launch** (owner, #1955): displays keep the frame long poll and post acknowledgements
to `PLAY_ACK`; no WebSocket. **Displays**: the TV (role `display`) and phones mirroring narration
(#1951). Each gets `PresentationItem { display_epoch, presentation_seq, item_id, kind, recipients,
moment_id, priority: Required | Optional, expected_ms }` in frames with a rising `frame_seq`.

**Acknowledgements** (`PLAY_ACK`, `deny_unknown_fields`, at most 1 KiB): accepted only for the exact
issued item of that display and epoch; per item one `started`, then one terminal (`ended` or
`interrupted`; the first wins); duplicates counted and ignored. The WASM page sends `started` after
`decode()` resolved and two animation frames passed (pictures) or after `playing` and 200 ms of
element time (audio); paint and audibility are confirmed by the evaluation (ADR 0005).

**Every item ends.** No `started` within `ack_wait_ms`: one resync, then `unconfirmed`. A `started`
item without a terminal by `expected_ms + ack_grace_ms`: `ended_unconfirmed`. Both count as missing
and playout moves on; a lost acknowledgement never holds the table. **Resync never skips a
`Required` item of a step whose playout has not ended**: a lagging or reconnected display (new
epoch) is brought to the current state but replays the current step's required items from the first
not ended; only `Optional` items and finished steps are skipped (`skipped_for_resync`). A pause
replays the cut line from its start. A caption ends no earlier than its voice and
`caption_dwell_ms`; the next line starts only after it.

**Published history** is the delivery-time record of published items with their recipients; the
journal, "what just happened", the recap and the wrap-up read only it (#1935, #1916, #1926).

**Picture gate**, one definition for every flip (A4). `received_ms` is stamped at the seat route; an
action is eligible from the moment its intent is read with a kind whose handler needs a plate (a
move, an entry, a close look); its `t` is the first `started` of its own plate on the TV minus
`received_ms` (crediting a replacement plate is S7's note). Misses: `t >= 60 000 ms`, no TV start,
`unconfirmed`, `TextFallback`, `Failed`. Actions superseded by X-card, End or Leave leave the set,
reported by reason. **The gate passes when the live run has at least `PICTURE_GATE_MINIMUM_SAMPLES`
(20) eligible actions and their nearest-rank p95 is strictly under 60 s**; fewer samples fail it.
Every plate records provider (fal by default hosted), size, per-stage times and cost;
`PictureOutcome` never delays a receipt.

**Keeping play moving.** Bash's 240-600 s waits are failure deadlines; plates take 70-150 s today.
Design starts at the intent decision, narration covers the render, approach steps are made ahead,
and on failure the last picture stays with the small notice and play continues on text (#1867).

## A13. Start, Continue, lifecycle and the production surface

**Placed host.** The placer starts the host with `--campaign`, `--catalog
<release>/content/adventures.json`, `--packs <release>/packs` and the descriptor **on stdin**
(`hosted-placement.md` 0.3, 1.2, 2.3); `adventure`, `session_phase`, `head_session`, `grant`,
`members`, `credit` and `safety_profile` are read at boot. The table has its own origin
`https://<session>.<table_domain>`: every link the host writes (media, fixtures, join) is built from
that origin, with no path prefix and no base rewriting. A pack failure exits `NoAdventure` (71),
`PackInvalid` (72) or `StoreUnavailable` (73).

**Session zero prepares; Start only checks.** In the lobby, a hero's lock-in starts its persona,
reference sheet and look, and the first lock-in (or a change of party, settings or profile) starts
the opening scene, each as `Lobby`-scope claims against placement's lobby reservation
(`hosted-placement.md` 2.1, 2.5) and each stamped and recorded with its revision. The phones and TV
show preparation progress. Start makes **no** generation call: it checks that every seated hero's
and the opening's prepared revision is current, else `hero_not_ready { seat }` or
`opening_not_ready` with the lobby open while session-zero work finishes.

**One activation handshake, for Start and Continue.** The party is the seats at the table; a
signed-in member who never joined neither blocks nor joins it (owner).

1. **Check** on the host's or acting host's tap: `Prepared { kind: New | Continue { from_run },
   controller, host_revision, campaign_revision, content_revision, lobby_revision, hero_revisions,
   opening_revision, safety_profile_revision, party }`; a failure keeps the lobby open with a typed
   reason everywhere and the outbox entry `prepare_failed`.
2. **Request**: one commit records `StartPending { prepared_digest, party }` and the outbox entry
   `start_requested`, resent until answered; the portal answers `start_granted { grant_id, roster }`
   for this session from its durable decision, or `start_refused { blockers }`. Dev builds grant
   locally.
3. **Starting**: a commit fenced by every prepared revision, including `host_revision` (a controller
   replaced meanwhile refuses it `prepared_stale`), requiring `roster == party`, writes `Activation
   { state: Starting, kind, grant_id, session, run_generation, party, content_revision, dice_seed,
   prepared, lobby_head }` with `lobby_head` pinned and, for New, the reset (`clear_quests`,
   `kit_for_day`, hero looks), plus the outbox entry `activated`. While `Starting` nothing of the
   run is delivered and play actions get `starting` (retryable).
4. **Active**: the portal's acknowledgement of `activated` is committed as `Active`; only then is
   the opening delivered, play admitted and `Run`-scope claims made; the pin is dropped.
5. **Abort**: a refused or not-committed Starting commit, the host's End during the handshake (A7)
   or a drain during it commits and sends `start_aborted { grant_id }` (the portal reverts run
   funding to the lobby reservation, `hosted-placement.md` 2.5). A grant the portal aborted while
   the head says `Starting` restores the run documents of `lobby_head` and commits `Ended {
   start_aborted }`; receipts, watermarks and the outbox carry forward (no run action had a
   receipt). Indeterminate: exit `StoreFault`; on restart the head decides.

**Continue** is the same handshake with `kind: Continue` for the new portal session: it consumes the
previous `Ended`, starts a new generation under the new grant, resets nothing, and runs downtime
(#1949) and the voiced, shown recap (the host may `SkipRecap`, #1916) only after `Active`.

**Lifecycle.** `Activation.state` is `Starting`, `Active` (resumed at boot with its pause causes),
`Ending` or `Ended`. At boot a head whose run belongs to an earlier session the portal ended or
abandoned (`head_session`, #1928) is committed `Ended { that cause }` first, and a host whose head
holds `Ended` reports `StatusReport.run = Ended` from boot, so it is never taken as ready.

**Outbox.** `prepare_failed`, `start_requested`, `start_aborted`, `activated`, `ended` and `usage`
are durable `LifecycleOutbox` entries with stable ids, sent by id and `seq` until acknowledged and
deleted on acknowledgement; settlements are derived from attempts (A2). The process owning the
campaign root sends every unacknowledged entry under its own generation.

**Production allowlist** (`development/production-routes.json`: method, path, disposition). F6 lists
exactly the routes mounted at F6; a slice that mounts a route adds its row (S2: `PLAY_ACK`;
placement H3: `/tv`, `DISPLAY_FRAME`).

| Router | Paths at F6 | Disposition |
| --- | --- | --- |
| `playground::player_router` | `PLAY`, `THEME`, `PLAYGROUND_DICE_FILE`, `PLAYGROUND_PACKAGE_FILE`, `PLAYGROUND_CAPABILITIES` (GET) | production; capabilities says `dev_surfaces: false` |
| | `FIXTURE_LIST` | dev only; fetched only when capabilities say `dev_surfaces` |
| | `FIXTURE_FILE` | production only by a self-authenticating link under a grant for the fixture the caller's frame names (the join screen's fixture granted to `Join`) |
| `player::routes` reads | `PLAYGROUND_FRAME`, `PLAYGROUND_MEDIA_FILE` (GET, grant-checked) | production |
| `seat::routes::player_router` | `PLAY_ROOM`, `PLAY_HELLO`, `PLAY_JOIN`, `PLAY_JOIN_CODE`, `PLAY_JOIN_STATUS`, `PLAY_HEROES`, `PLAY_SEAT_VIEW`, `PLAY_SEAT_ACTION`, `PLAY_SEAT_TRANSCRIBE` | production |
| `creation::routes::player_router` | `PLAY_CREATION`, `_CHOOSE`, `_SURPRISE`, `_SUBMIT`, `_REOPEN` | production |
| `persona::check::seat_router` | `PLAY_SEAT_ROLL` | production |
| `seat_pages::player_router` | `PLAY_SEAT_PAGES` | production |
| `look::routes::player_router` | `PLAY_LOOK`, `PLAY_LOOK_CONTROLS`, `PLAY_LOOK_START`, `_ROLL`, `_AGAIN`, `_REFINE`, `_KEEP`, `_DISCARD`, `_LOCK`, `_DETAILS` | production |
| everything else (`/dev/*`, `CLIENT_REPORT`, `REVISION`, `CONTROLS`, `/canvas.json`) | | not mounted |

**Tests** (`--no-default-features`): mounted routes equal the file both ways; each allowed route
answers a valid authenticated request with success (the pre-join fixture with a join token
included); every `df_playground::path` constant and every listed path with a disallowed method
answers 404 or 405; a link stops answering after its grant or credential is revoked; the binary
refuses every dev verb; a browser smoke of the shipped WASM shows no toolbar, dev phone view or
404/405 request.

## A14. Owned tasks, bounds and deadlines

**The owner thread never awaits.** It `try_send`s; a full consumer leaves the item in the owner's
own bounded outbox. Completions, terminal receipts and controls reach it on a **reserved mailbox**
that work cannot fill. **`XCard` and `End` have reserved capacity at every hop**: the phone's
`safety` lane, the controls lane's reserve, the reserved mailbox, and outbox room for one `ended`;
no other traffic can take it. Delivery to the owner is not durability: under `StoreUnavailable` or a
store fault no receipt is shown until it is committed (A1).

| Resource | Bound | Overflow, expiry, cancellation |
| --- | --- | --- |
| `ScenarioOwner` | one per active campaign, in the run slot | End and drain: A7; shutdown: children cancelled, joined within `CHILD_JOIN_MS`, then aborted; process loss: boot recovery |
| Children (made-ahead step 1 per group, frame watch and playout 1 per display, music 1, renders `MAXIMUM_RENDERS_PER_GROUP`, gate calls `MAXIMUM_GATE_CALLS`) | tagged `{run_generation, group, scene_revision, op}` | a full kind makes its producer (a child) await within its stage deadline; results fail their fence |
| Every external call | a caller-owned deadline (`Wait::Work`) | a typed result: a decision stage `OfferedBack { Unreached }` (or `Unknown`, R-doubt), a cosmetic stage its fallback |
| Parked operations | per group's slot queue, one private per seat | end by receipt; `Wait::Player` has no deadline (owner); exempt from the queue lease |
| Displays | `display_lag_limit` | resynced (A12); producers never wait on a display |
| `pending_commands` | `MAXIMUM_PENDING_COMMANDS`, public before private | `Busy { wake }`; the sender awaits the wake within its stage deadline and resends; on expiry its typed receipt goes by the reserved mailbox |
| Owner backlog | `OWNER_BLOCK_ALARM_MS` | new player admissions get `busy` and new paid starts wait; commits, completions and controls go on |
| `LifecycleOutbox` | `MAXIMUM_OUTBOX_ENTRIES` unacknowledged, with room reserved for `ended` | at the bound no new paid claim and no Start or Continue begins until acknowledgements drain; acknowledged entries are deleted |
| Attempts | until the run ends plus `ATTEMPT_RETENTION_RUNS` and their settlement is acknowledged; request and result bytes within `MAXIMUM_ATTEMPT_BYTES` per campaign; `Unknown` kept as liability | over a bound new paid admission is refused (fail closed) |
| Receipts | A2's watermark; an old device epoch's after the new device has shown them | evicted oldest first |
| Manifests and segments | last `MAXIMUM_RETAINED_HEADS` heads plus the Start pin | unreferenced swept |
| Canonical lists (visited, memory, history) | large named limits | a typed refusal to the host, never silent eviction |
| A stuck commit worker | cannot be cancelled in process | A1: alarm, then indeterminate and exit |

## A15. Observability

Typed `RUNNER` events through `observe/record.rs` (audit line and OTEL attributes from one value, no
sampling): `turn_start/end`, `ask_open/answered`, `intent`, `stage`, `step`, `commit`, `line`,
`plate_*`, `control`, `stale_result`, `gate` (ids only) and A12's playout events, each added by the
slice that adds its producer. **Private identity:** from S1, a private operation, an X-card and a
safety addition carry only `private_op` (A2), so every downstream record that carries the key (the
text service's `scope` and `operation`, `text.rs:334-362`; attempt events,
`text_attempts.rs:699-706`; media attempts) carries the surrogate; S3 and S4 search the emitted
corpus of an X-card and a safety addition, S10 of a whisper, for the seat-bearing id and the private
words. **Ingestion:** S2 runs the shared path through an exporter outage (spool grows, lag reported,
recovery without duplicates), a full spool (an explicit lost range) and saturation, each
distinguishable, with the owner's serve latency held (`observability.md`, "Ingestion reliability").
Parity tapes use synthetic content only.

## A16. Shared contracts, ports, enforcement and the interface index

The coordinator freezes each contract in the first slice where it carries traffic; that slice writes
its rustdoc and its `planning/built-interfaces.md` entry, and **every slice's gate audits the public
interfaces it changed or removed**.

| Slice | First traffic |
| --- | --- |
| F0 | the fixture host's record mode, barrier events and legacy dice hook |
| F1 | `CommitStore` v2 (`open`, `commit`, `pin`, `load`, `sweep`), `CommitOutcome`, `RestoreError`, `OpenedStore`, the fence state and `HeldWork`, `publish` and `DeliveryFilter` at every delivery; `commit_alarm_ms`, `commit_fault_ms`, `MAXIMUM_RETAINED_HEADS`, `MAXIMUM_PINS` (`restore()` is `open()`, with `Locked` and `NotRetained`; the Start pin has a cap, an age limit and an idempotent unpin) |
| F2 | `WorldDocument` and the converted plans (inventory, place, names, persona state, memory) |
| F3 | `RunOpId`, `OpKey`, `private_op`, `DiceSource`, `StepReceipt`, `PendingEffect`, the file `AttemptStore` adapter, media attempts and `MissingBytes`, the claim port with its fake and A2's transition table |
| F4 | `IntentOutcome`, the located-span intent schema |
| F5 | `ScenarioDef`, the pack manifest and revision layout, `scenario pack`, `scenario check`, catalog `/2` |
| F6 | the allowlist file, `MediaGrant` and the self-authenticating link (fixtures), the `Join` audience |
| S1 | `StepCommit`, `Effect` (`Witness::Public` only), `Fences`, `InFlight`, continuations, phone lanes and the watermark, `RunnerWork`, `OwnerQueue::park`, `GroupId`, `Audience`, `Recipient`, `Observer`, the visibility rule, `ModelContext`, `Voicing`, the existing speech port as the voice port, the output gate (`ok` only), `Activation` states, the text and transcription ports, the first `RUNNER` events |
| S2 | `PresentationItem`, `frame_seq`, `Stop`, playout events, `PLAY_ACK`, `caption_dwell_ms`, `ack_wait_ms`, `ack_grace_ms`, `display_lag_limit` |
| S3 | control kinds and the reserved control capacity, pause causes, authority checks, membership fences and the membership input, the member lease, `LifecycleOutbox` with `ended`, drain intents |
| S4 | the gate's safety verdicts and disclosure checks, `SafetyStamp`, `Suppressed`, `SafetyAdd`, the profile control |
| S5 | session-zero preparation records, `Prepared`, `StartPending`, the grant and `Starting` state, the outbox's Start entries, the start flags and descriptor fields; `StartExit` is placement T0's |
| S6 | `Witness` variants, `Knowers`, `RollTapped`, `PendingRoll`, `HandOff::CombatStub`, `EndStub`, slot reservation, `Ruling`, `Decision`, `Override`, the scan port |
| S7 | picture grants, `PictureOutcome`, the image port (fal by config, placement K2), plate and insert events |
| S8 | the clock-advance step, `Fired`, the music port, figure events |
| S9 | `ApproachState` |
| S10 | the private lane, `PRIVATE_PROVIDER_SLOTS` |
| S11 | per-group rings, `OwnerQueue::position` per group |
| S18 | removal entries for everything S18 deletes |

**Enforcement.** Player and model text are the crate-wide newtypes `PlayerText` and `ModelText`,
with no `PartialEq`, `Deref<Target = str>` or `AsRef<str>`; `expose()` call sites are allowlisted by
`development/check-runner-boundary.py` (prompt building, span checks, the beats parser). Every
provider adapter is `pub(in <its port module>)`, so the compiler makes the port the only way in; the
scan entry stops choosing its supplier from the environment (`locate/scan.rs:200-254`). The script
also fails, for `runner/` and every lifted service: dev client imports, sockets,
`std::process`/`tokio::process`, checkout paths, and an unconverted store in an `Effect`.

## A17. Parity

- **Baselines (F0)**, recorded from bash against the fixture host and saved under
  `development/parity/` (tape, script, initial snapshot, rows, bash commit): R1-R5, J1, D1 and J3
  (the 100 random actions, generated once from a seed per #1899). Nothing of bash is deleted before
  all are there and every tape replays.
- **Legacy dice.** Before F3 the check kit draws directly (`flow.rs:264-270`); F0 adds a
  fixture-only dice hook to the fixture host's kit (`dev-surfaces`) that records each roll in record
  mode and plays it back in replay, so R2 and J3 compare actual roll values and their effects.
- **Scripts.** R1 = 20 look, talk, ask, done and clarify lines from `S0`; R2 adds act, trade and
  roll lines including hostile acts; R3 close looks; R4 ways, revisits and entries; R5 approaches;
  J1 the journey from `J0`; D1 the painter's day from `D0`. A slice compares the fields of its
  handlers.
- **Barriers** are fixture-host events both runners go through (`ask_set`, `line_taken`, `notice`,
  `position_shown`); each phone input is released only at its barrier, so every answer precedes any
  deadline and the journey's auto-answer never fires in a replay.
- **Tape** keyed by `(row, judge kind, occurrence in the row)`; the parity subset of each call's
  facts is compared and reported, failing only if an `equal` field differs; judge kinds bash never
  calls (the gate, a re-judgment) are answered by fixture judges outside the tape.
- **Rows:** `n`, `seat`, `input`, `intent`, `handler`, `place`, `inventory_delta`, `coin_delta`,
  `thing_state_delta`, `roll`, `speech`, `visibility` (from the fixture host's projections),
  `notice`, `sights` are `equal` unless an AD says otherwise; `stub` and `receipt` are host-only;
  timings and picture outcomes are reported. Runner ids renamed by first appearance.
- **No bash oracle** for `@flow` story quests (bash's storyteller writes its own lines,
  `market-thread.sh` 810-827, `play_flow` 1087), groups, private play, pause or several explore
  seats: host scenario tests plus the live run. The tape replay checks structure; the live run is
  judged on live evidence for wording, pictures and latency (owner).

| AD | Difference (owner decision) | Row | Downstream |
| --- | --- | --- | --- |
| AD-1 | no auto-answer | none differs under barriers | equal |
| AD-3 | bash ignores pause | pause rows host-only | equal |
| AD-4 | bash skips a `late` walk sight | `sights` | equal |
| AD-5 | the journey voices the raw line in bash | `speech` | equal |
| AD-6 | the painter's declare line voiced whole in bash | `speech` | equal |
| AD-8 | bash's `Done` ends the roam; the host's passes the turn | the row | the script ends there |
| AD-9 | bash drops an answer to a closed ask; the host offers it back | `notice` | equal |
| AD-10 | a hostile act ends at the combat stub on the host (#1890) | `intent`, `handler`, `roll`, damage equal; `stub` host-only | blocked seats' rows host-only until the script's `EndStub` |

## A18. Joint order with `hosted-placement.md`

A slice's test uses only what precedes it. Where a runner slice needs a later placement boundary it
tests through a fixture, and the first integrated slice repeats the case for real:

| Runner slice | Fixture | Integrated check |
| --- | --- | --- |
| F3 send check | flags in the claim fake | S3 (real pause, revocation), K1 (real permits) |
| S3 membership, silence | the membership input on the dev loopback | H3 (`/control/revoke`, the member lease) |
| S5 Start and Continue | the callback fake; phones only (the production build has no TV route before H3) | A1 (portal Start and a first paid Continue turn), H3 and placement S1 (the TV's hero introductions and second language) |
| S12 drain and wake | the drain intent on the dev loopback | L1 (`/control/drain`, wake) |

Order: (1) runner F0-F6; placement P0, T0, R0. (2) Runner S1-S4. (3) Runner S5; placement H1, H2,
R1, D0, K1, H3, A1, E1. (4) Runner S6-S12; placement L1, K2. (5) Runner S13; placement S1. (6)
Runner S14-S17 on placed candidates (A4); then S18.

# Part B. Feature attachment register (#1918)

Each row's contract (input, owner transition, audience, persistence, tests) is written in the
slice's design note before that slice is built; this table fixes the slice and the seam.

| Issue | Slice | Seam |
| --- | --- | --- |
| #1865 host owns explore state | F2, S8, S9 | A1 |
| #1866 picture within 60 s | S7, S14 gate | A12 |
| #1867 text play without pictures | S7 | A12 |
| #1868 split party | S11 | A8 |
| #1869 ways, walk sights, title chip | S8 | A12 required items |
| #1870 approach, run, back away | S9 | A1, A14 |
| #1871 Stealth | S6 | A2 dice, A6 `Check` |
| #1872 enter and leave buildings | S8 | A1 |
| #1873 map taps, heard-of places | S8 | A3 typed input, A6 knowers |
| #1874 reading writing | S6 | A1 |
| #1875 inserts on TV and phone | S7 | A12 |
| #1876 accurate finding | S6 | A1, A2, scan port |
| #1877 self-recognition | S7 | A6 context |
| #1878 Talk through the intent judge | S1 | A3, A10 |
| #1879 unique names | S6 | A6, A1 names |
| #1880 conversations | S1 | A10 `Npc`, A6 |
| #1881 what people know | S6 | A6 observer rules |
| #1882 invented people | S7 | A1, A2 |
| #1883 Bag sell change | S6 | A3 (a step), A5 gate |
| #1884 coin and shop machines, restock | S6, S8 | A3, A9, A8 reads |
| #1885 haggling | S6 | A2 |
| #1886 containers | S6 | A1, A8 |
| #1887 locks and keys | S6 | A1, A2 |
| #1888 giving | S6 | A1, A6 witness |
| #1889 hit points | S6 | A1 |
| #1890 combat stub | S6 | A7 blocked heroes, AD-10 |
| #1891 town consequences | S6 | A6 witness, A9 |
| #1892 shove and grapple | S6 | A2, A1 |
| #1893 narration variety | S1 | A6 context |
| #1894 story quests | S17 | A11 `@flow` pack |
| #1895 quests and clues in free roam | S13 | A1, A6 party audience |
| #1896 notebook | S13 | A6, A3 `Note` |
| #1897 town-to-tomb | S15 | A11, A3 |
| #1898 painter's day | S16 | A11, A10 |
| #1899 100-action replay | F0, S14 | A17 |
| #1900 leaving withdraws the roll | S6 (explicit), S12 (timed) | A7 `RollTransfer` |
| #1901 player checks, Heroic Inspiration | S6 | A3 Roll-page check, A2 reroll |
| #1902 conditions | S6 | A1, A9 |
| #1903 rests | S12 | A2 continuation lane, A9 advance step |
| #1904 day clock | S8 | A9 |
| #1905 light and darkness | S8 | A9 |
| #1906 utility spells | S6 | A3 Cast reservation |
| #1907 lines and veils | S4 | A5 |
| #1908 X-card, host pause | S3, S4 | A7, A5 |
| #1909 host controls on the phone | S3 | A7 authority |
| #1910 TV playout | S2 | A12 |
| #1911 music | S8 | A12, music port |
| #1912 voices | S2 | A10, A9 |
| #1913 speech to text | S1 | A3 (a draft the player confirms), A2 transcription effect |
| #1914 phone pages live | S14 (page and tap matrix) and each slice | A12, A3 |
| #1915 end and continue | S3, S5, S12 | A7 End, A13 |
| #1916 previously on | S12 | A12 history, `SkipRecap` |
| #1917 plans up to date | none | docs |
| #1919 pause | S3 | A7 |
| #1920 auto-pause | S3 (`TvLost`), S12 | A7 causes |
| #1921 jump in | S12 | A7 `ApproveJoin`, A5, A6 recipients |
| #1922 jump out | S3, S12 | A7 |
| #1923 rejoin, device switch | S12 | A7 device switch, A2 ids, A12 epochs |
| #1924 acting host | S12 | A7 `HostChange` |
| #1925 turn queue | S11 | A8 |
| #1926 end session | S3 | A7 End, A12 |
| #1927 credit | S12 | A7 `Credit`, continue on text |
| #1928 abandoned sessions | S5 (boot reconciliation), placement L1 (sweeper) | A13 lifecycle |
| #1929 generated backstory | none (creation) | - |
| #1930 backstory is flavour | S6 | A6 flavour slot |
| #1931 hero introductions | S5 | A12 |
| #1932 player voice | S2 | A9, A10 |
| #1933 session zero tone | S5 | A9 |
| #1934 novice help | S13 | A6 context (seat audience) |
| #1935 journal | S13 | A12 history |
| #1936 people remember | S6 | A6, A1 memory |
| #1937 factions, reputation | S6 | A6 witness |
| #1938 campaign scope | F1, F2, S6 | A1 campaign documents |
| #1939-#1942 private play | S10 | A6 private lane |
| #1943 overland travel | S8 | A9 |
| #1944 traps | S6 | A1, A2 |
| #1945 hazards, death saves | S6, S8 | A9, A3 continuation |
| #1946 companions | S11 | A1, A8 |
| #1947 mounts | S8 | A1 |
| #1948 stash and loot | S6 | A1, A3 typed claim, `Decision` and `Override` |
| #1949 downtime | S12 | A13 Continue |
| #1950 table language | S5 | A9 |
| #1951 accessibility | S2 (narration captions on the phone), S7 (read aloud); text size, labels, targets and contrast are #1951's own `df-playground` work | A12, A6 grants |

# Part C. Slices

Each slice ships behind `host_dev` unless it says otherwise. Its acceptance enters at a real entry
point (a phone route, a dev route or the host binary) and uses only what precedes it (A18); kills at
every stage it adds repeat no decided stage, die or paid call; its gate includes A16's interface
audit; every slice gets an independent running-output evaluation (ADR 0005). "Must resolve in the
slice design note" lists findings local to the slice, designed and judged when it starts.

**F0. Parity harness and baselines.** Files: `development/parity/`, the fixture host's record mode,
barrier events and legacy dice hook, row canonicalization. Accept: every A17 baseline recorded and
every tape replayed to bash under its barriers reproduces its rows, rolls included. Gate: tool. Must
resolve: "the seeded 100-action list has no constraint placing `Done` last, while AD-8 terminates
the Bash script there; AD-10 makes the blocked seats' rows host-only without saying what outcome
must appear for each submitted action in that interval; require an explicit paired disposition for
all 100 rows."

**F1. Commit protocol.** Files: `engine/commit.rs`, `engine/committer.rs`,
`engine/owner/{save,batch}.rs`, `engine/owner.rs`, the conformance suite. Accept, through the engine
submit route with scripted faults: every A1 case, including a control during a write that stands
and is withheld at delivery; views answer while a write stalls; `AuthorityLost` exits `FenceLost`;
A1's cost gate. Gate: all builds.

**F2. World truth in the checkpoint.** Files: `world/inventory/store.rs`, `world/store.rs`, names,
persona state and memory stores, the inventory and place routes, `seat/routes.rs` Bag and Buy as
owner commands for bash tables. Accept: a trade under crash injection is whole or absent for every
reader; two seats buying the last item: one succeeds; two campaigns on one data root share no name,
persona state or memory (#1938); A1's cost gate. Parity: same documents as the old files. Gate: all
builds.

**F3. Operation identity and paid calls.** Files: `runner/op.rs`, `DiceSource`, `private_op`, the
file `AttemptStore`, media attempts, `PendingEffect`, the claim port and its fake, `StepReceipt`,
the check-run route's `op` and `seed`. Accept, through the check-run dev route: a crash after the
roll gives the same die; every row of A2's transition table (a refused claim, a lost reply inspected
to `Unclaimed` and to `Claimed`, a proved-unsent cancellation reclaimed only after its
acknowledgement, a deadline after a possible send, a crash after a billed result re-reported at
boot); a settled image whose bytes are gone is `MissingBytes` with no second call; a changed request is `RecoveryMismatch`.

**F4. Intent outcomes and spans.** Files: `persona/line_judges.rs`, `persona/intent.rs`, the callers
of `judge_until_valid`, `intent_tests.rs`. `Unreached { Transport | Malformed }` when no try was
schema-valid (each try's cause recorded) is offered back; some schema-valid and none valid in code
is `NoReadingStands` (for intent an act, owner); `Clarify` is a receipt. Accept: per-caller tests
with mixed tries; a spoken fragment overlapping a deed of another kind and a deed step with no or an
unlocatable span are refused and asked again.

**F5. Parser, packs and catalog.** Files: `runner/{def,beats}.rs`, `scenario pack`, `scenario
check`, the manifest and revision layout, the four packs, `town-to-tomb.beats` lines 17-19,
`df-campaign/src/catalog.rs`, `content/adventures.json`, `check-runner-boundary.py`. Accept: all 26
files parse with line-numbered errors; each pack verifies from an installed copy without the
checkout; a changed byte changes `content_revision`; a `..` path or a symlink is refused; the
catalog refuses `/1`; a bash Start of explore and the journey is unchanged. Must resolve: "retain
pack revisions by continuable campaign, and resolve the pinned revision independently of the
catalog's new default."

**F6. Production surface.** Files: `development/production-routes.json`,
`tests/production_surface.rs`, `MediaGrant` and the fixture link, the `Join` audience,
`df-playground/src/app/assets.rs`. Accept: A13's tests over the routes mounted at F6; the dev page
still lists and loads fixtures. Gate: production builds.

**S1. Runner skeleton and one path.** Files: `runner.rs`, `runner/{owner,ask,turn,voice,context,
gate}.rs`, dev activation (local grant and seed), `handlers/{ask,talk,look_told,done,clarify}.rs`,
`OwnerQueue::park`, continuations, the slot (one group), the pipeline's ADMIT for parked work,
`scene_of` over the snapshot and a place, `ModelContext`, `seat/routes.rs` (queue path,
transcription), `df-playground/src/app/seat.rs` (A2's lanes and answers). Accept, through
`PLAY_SEAT_ACTION` and `PLAY_SEAT_TRANSCRIBE` on a `host_dev` table with a fake of the existing
speech port: one interpretation per line; each answer class of A2, including `said_conflict` while
the original is parked and after its receipt, two tabs and a takeover; a nested ask answered on the
`continuation` lane after the queue lease has elapsed and after a restart; a closed ask at serve and
at commit offers the line back; an addressee gone at commit is `Clarified`; a pure-deed look on the
Talk page is applied with zero `Player` voicings and its narration voiced as `Narration`; a mixed
line voices exactly its spoken words; an NPC reply with deed words in `spoken` or a disallowed fact
is refused by the gate; a 24-hour clock leaves every ask open. Parity: R1. Must resolve: "if a
recording upload succeeds and its reply is lost, `PLAY_SEAT_TRANSCRIBE` has no specified ID and
digest that recover the original effect and draft."

**S2. Playout and acknowledgements.** Files: the playout plan, `frame_seq`, `Stop`, `PLAY_ACK` and
its row, display epochs and queue, the WASM ack sender, published history, the phone narration
captions (#1951). Accept: every legal and illegal ack sequence, a lost `started` and a lost terminal
each ending the item; a reconnect replays the current step's required items; an obsolete long-poll
response after `Stop` is discarded; captions keep dwell and order; A15's ingestion cases. Parity: R1
with reported timings.

**S3. Controls.** Files: `runner/control.rs`, control kinds and reserved capacity, A3's control
checks, membership fences, the member lease, `Host` and `TvLost`, End, `LifecycleOutbox` with
`ended`, drain intents, Leave, `Done`. Accept, with the membership input on the dev loopback (A18):
pause holds a result and the voice and delivers a landed write only at resume; the display back
resumes by itself; a replaced host's queued End is refused; End while paused wraps up (fixed words
when the claim is refused); a crash between `Ending` and `Ended`, and one after `Ended` before its
callback, each recover; **an X-card and an End behind an unreceipted earlier control, with the
callback receiver down and the outbox full, still take effect**; a revoked seat's operation is
`Superseded { Revoked }`; silence holds signed-in seats only; the emitted corpus of an X-card holds
no seat-bearing id. Parity: R1 with controls (AD-3).

**S4. Safety.** Files: the gate's safety and disclosure verdicts, `SafetyAdd`, the profile control,
the seat-private store, `SafetyStamp`, `Suppressed`, the X-card mapping. Accept: a line refuses the
effect before commit; a profile change before commit repeats the check, and after it every
stale-stamped item is withheld in Bag, Map, memory, model context, history and queued audio until
checked; a veil shows only its gated reframe; any unreached gate call is retried exactly once then
dropped; an X-card with the store stalled stops captions and buffered voice at once, and a write of
that moment in flight stands and is withheld at delivery; a crash before the X-card's record, with the
initiating phone gone, leaves the moment withheld; the corpus of a safety addition holds no
seat-bearing id or words. Parity: R1 with an empty profile.

**S5. Production Start and Continue.** Files: session-zero preparation, the start flags and
descriptor fields in `run_serve`, catalog and pack binding, `runner::prepare` (checks only),
`lobby_step`, the handshake, `Starting`, the outbox's Start entries, boot reconciliation, Continue,
table settings. Accept, production build, test catalog, no bash, the callback fake, phones (A18):
heroes and the opening are prepared during session zero and Start makes no generation call; Start by
the host delivers nothing of the run and admits no play until `activated` is acknowledged;
`start_refused` keeps the lobby open; a controller replaced while the grant is in flight refuses the
Start; a crash between `start_requested` and the grant replays it; a lost acknowledgement is resent;
End and drain during the handshake each abort it; an aborted grant with a `Starting` head restores
the lobby with receipts and outbox kept; an abandoned earlier session is reconciled; a host booting
on an `Ended` head reports `run = Ended`; links use the per-table origin; a newer heartbeat profile
raises the revision; End, then Continue through its own grant, then a first turn, with a lost
activation reply and a restart.

**S6. Act, things, trade, rolls, rulings, the stub.** Files: `handlers/{act,trade,check,bag}.rs`,
typed `ThingState`, find and search through the scan port, `RollTapped`, `RollTransfer`, Bag, Buy,
Note and clue steps, Cast's reservation, Roll-page checks, `Knowers`, `Witness`, read sets, rulings,
decisions and overrides, `HandOff::CombatStub`, `EndStub`. Accept: a check that does not resolve
resolves nothing; a roll tapped before a pause survives a crash; a roll offer shown, its old
checkpoint swept and the host restarted, then the tap resolves from the continuation; explicit Leave
hands the roll to the host or withdraws it (#1900); a dropped cast returns its slot; a stale stock
read ends with a notice; a Bag sale passes the gate before commit; a ruling is applied the same way
the second time; a contested loot claim is decided and the host's override replaces it; an
unwitnessed effect leaves another seat's projection unchanged; a fight blocks only its heroes.
Parity: R2 (AD-10).

**S7. Pictures.** Files: `FrameWatch`, inserts, poses, image gating, `PictureOutcome`, plate
ownership, picture grants, the image port, plate and insert events. Accept: a phone mirror's start
is not counted; an X-carded moment's and a left seat's links stop answering; the phone reads
narration aloud (#1951); a held picture shows at resume; a failing provider gives text play with the
notice, then recovers; A12's gate computed over an injected sequence, including fewer than the
minimum samples. Parity: R3. Must resolve: "a newer same-group plate can credit an unrelated action
solely because its revision is high enough; require a causal replacement."

**S8. Movement, time and music.** Files: `handlers/movement.rs`, `movement::act` lifted with
`SightPolicy::ShowAll`, visited records, the Map tap, the clock-advance step, `Fired`, tempo, the
music port, figure events. Accept: sights in order, none dropped; revisit without a new design;
entry into a locked thing refused from persisted state; a crash during an advance (after one due
effect was gated) resumes it and fires each effect once in A9's order; an interruption cancels a
later benefit; music crossfades and ducks under every voice clip, with a listening check (#1911).
Parity: R4 (AD-4).

**S9. Approach and made-ahead.** Files: `runner/ahead.rs`, `handlers/approach.rs`, `ApproachState`.
Accept: keep walking takes the step made ahead; a different target drops it and its commit fails its
fence; restart resumes the approach. Parity: R5.

**S10. Private lane.** Files: the private lane and mailbox, its provider slots, `Phones`, party
chat, whispers' base path. Accept: A6's paired tests at one and three seats; party chat absent from
every model request; a burst of private commits delays a public commit by at most one commit; the
corpus of a whisper run holds no seat-bearing id or words. Must resolve: "a distinct whisper to the
DM, a whisper to a character, and an actual secret roll that stays off the TV."

**S11. Groups.** Files: `df-table/src/owner_queue*.rs` (per-group rings, property tests), the TV
holder, operation states, destinations, companions. Accept: every A8 destination, including a merge
with a `Waiting` and a `Ready` operation and a seat moved by another's effect; a group `Waiting` on
a roll with queued Talk is not runnable while another plays, and a `Working` group keeps the TV
until its step ends; hand-off at once when idle; the pass-over moves positions only; a companion is
hired, directed and travels with its group (#1946); a live run from two and four phones that splits
and merges (#1868).

**S12. Presence, host and session.** Files: `runner/presence.rs`, `seat/presence.rs`, `AllAway`,
`Credit` and continue on text, `HostChange`, device switch, departure, rests, drain and wake (the
drain intent on the dev loopback, A18), downtime, recap. Accept: all away then a phone back waits
for the host's Resume; `low` warns only, `spent` pauses until top-up or continue-on-text, a refused
text claim offers the line back, and a top-up leaves a host pause set; a device switch keeps the
seat's operations; ten minutes away writes the hero out and leaves its ask and roll waiting until
Return or the host's choice; an idle drain with a phone just back is `drain_refused`; a `restart`
drain comes back resumed and paused; drain then wake comes up paused; acting host; Continue runs
downtime once and a recap the host can skip. Must resolve: "jump in and out can pass without a
narrated entrance and return, or without enforcing host approval; the rest-answer case can pass
while the server silently enrolls another hero."

**S13. Free-roam quests, clues, notebook, journal and novice help.** Files: free-roam quest and clue
effects, the Notebook (`Note` keep, share, pin), the journal read, novice help in the seat's
`ModelContext`. Accept, from phones: a quest found, accepted, carried across End and Continue, and
finished (#1895); a clue on the Clues page and the TV; a party note reaches every phone; "what just
happened" reads only what a seat may read; a novice seat gets guided first turns and "What can I
do?", another seat none (#1934).

**S14. Explore flip.** A4's gate for `explore` (catalog `runner: host`, party seats): J3's tape
replay against its baseline and the live 100-action phone run on the placed candidate (#1899), the
picture gate on that run (a miss goes to #1866), the phone page and tap matrix with screenshots and
link-drop recovery (#1914), promotion of the reviewed bytes.

**S15. Town-to-tomb journey.** `runner/journey.rs`. A4's gate, with from two phones: the party
reaches the reward; every ask passes the 24-hour test; scripted check, cast and riddle answers voice
only their spoken words and apply their action. Parity: J1 (AD-1, AD-5).

**S16. Painter's day.** `runner/day.rs`. A4's gate, with from a phone: a declare line voices only
its spoken words and uses its supplies; a painting is sold and leaves the gallery; the next day
starts clean. Parity: D1 (AD-6).

**S17. Story quests.** `runner/story.rs` over the `@flow` storyteller, its candidates through the
gate. A4's gate, with from phones: the party follows its own plan through board, clues and reward,
paid once; a hint never names which clues go together; no ask has a deadline. No parity (A17).

**S18. Cutover.** Delete the bash launch, `find_shell`, the boot check (`serve.rs:133-142`),
`DF_SCENARIO_SHELL`, bash's adventure paths, the `bash` and `host_dev` catalog values, `SeatTalk`'s
play-action dedupe, `once`, `Doing`, and their index entries. Accept: every baseline is in
`development/parity/`; the four #1856 boxes.

# 4. Decisions, dependencies and risks

### 4.1 Recorded decisions this design applies

From `planning/pre-combat-play.md`. "The in-host runner": session-zero preparation; the four
adventures with the `@flow` storyteller as story quests, beats threads and the gauntlet retired with
bash; a hostile line plays as today until #1890; unreached judge offered back, no reading stands is
an act; J3's new list; the pass-over moves the queue only; a picture in a pause is held; other
groups' background work runs; beats behind a refusing parser; a campaign-scoped file store until
#1841; structural parity; spoken words only; safety fails closed and retries once; a cut line
replays from its start; the TV hands over after the current step; a fight stops only its heroes
until the host ends it; the TV back resumes by itself, all-away waits for the host, credit waits for
top-up or continue-on-text; a late answer gets a notice and its line back; contracts frozen at first
use; timed displays are holds. "Hosted placement": one live table per campaign; `df_table_placer`;
release after 15 minutes all away, abandon after 12 hours, state kept; 120 s portal silence pauses
signed-in seats only; nginx edge; fal images by config; Start goes ahead without absent signed-in
members; an idle table charges nothing. "Transport at launch": the long poll stays; the RPC bridge
is later (#1955).

### 4.2 Dependencies and coordinator questions

- **Commerce** (`hosted-placement.md` 2.5): the lobby reservation, run funding, revert and close
  operations placement calls.
- **`hosted-placement.md`**, to stay consistent: `table_start_decisions` allows `granting`; its
  staging pure-deed case reads "zero `Player` voicings"; its order follows A18; its `activated`
  handling answers `Starting`; its §5.2 reclaims after an acknowledged `Cancelled` (A2). It already
  relies on `drain_refused`, the `restart` outcome, `dispatch_inspect`'s `Unclaimed | Claimed {
  permit }`, `run = Ended` at boot, the profile in descriptor and heartbeat, the per-table origin
  and the descriptor on stdin, all named here (A2, A5, A7, A13).
- **Coordinator:** the host's `media_library` acts as the resource choke point for the runner
  instead of `df-rpc-bridge`'s `Hub`, which the host does not link (A2).
- The `Start` control being host-or-acting-host follows `hosted-placement.md` 2.6; today any seated
  player may tap Start (`seat/routes.rs:1177`).

### 4.3 Risks

- **R1 Store conversion size.** Per slice, behind the boundary check.
- **R2 Commit cost.** Over 90 percent of a turn (S1 decision, 2026-11-02); admission and stage
  records add commits; segments limit each commit to what changed and they join the group commit;
  gated by A1's cost gate.
- **R3 Hidden bash behaviour.** Each becomes a typed outcome; the replays find the ones that matter.
- **R4 Picture latency.** 70-150 s plates against 60 s; S14 measures and blocks on a miss.
- **R5 Cross-crate changes.** `df-table` (park, continuations, ADMIT, rings, production bounds),
  `df-campaign` (catalog), `df-playground` (id allocation, acks, fixtures), placement.
- **R6 Spend.** Every paid call has a committed Pending effect, a claim and a send check before it
  goes; `Unknown` is never released.
- **R7 Shared files.** `serve.rs`, `seat/routes.rs`, `playground.rs`, `Cargo.toml` are edited by
  other workers; each slice coordinates them.
- **R8 Evaluation.** A fixture replay is not acceptance; each slice needs a phone-driven
  running-output check; the final gate is owner-observed.

### 4.4 Out of scope

Combat; XP and level-up; the PostgreSQL schema (#1841); the portal, edge and placer (#1864); the RPC
bridge (#1955); provider choice and pricing beyond config. Each has a port the runner calls.

# 5. Open findings by slice (round 9)

The design is frozen as the working design after round nine (coordinator, 2026-11-29). Each finding of
the round-nine verdict is resolved in the design note of the slice named here, and judged when that
slice starts.

| # | Finding | Slice |
| --- | --- | --- |
| 1 | Start can be aborted locally after the portal has activated it (lost acknowledgement; `StartPending` cancelled before a `grant_id`; refused funding; a revert behind a pending funding command) | S5 |
| 2 | An aborted Start and a real End can close the wrong session; a head must distinguish session, grant and terminal cause, with bounded reconciliation without a manager restart | S5 |
| 3 | Paid dispatch recovery: every `Dispatching` state, the single attempt that may send, `attempt + 1` only after an accepted cancellation, billed units kept across takeover | F3 |
| 4 | The output gate cannot validate a disclosure of a fact outside its input; freeze the evidence given to Jev and bind the verdict to candidate, audience and safety revision | S4 |
| 5 | A profile change or revocation has no cutoff for buffered delivery; `Stop` can be missed across reconnect; a crash before the X-card record can resume the cut moment's continuations | S4 |
| 6 | Emergency controls are not reachable: End and X-card share one lane; a full outbox blocks End's wrap-up and `start_aborted` | S3 |
| 7 | The staging gate has no production-admissible adventure; run it on the exact first flip candidate | S14 |
| 8 | R-order does not distinguish an invalidation from a hold (pause, portal-silence hold, a leaving hero's current step, controls between the second check and publication) | F1 (mechanism; per-control dispositions S3) |
| 9 | Receipt retention has no confirmed delivery boundary (cursor, body identity, eviction across interrupted admission and takeover) | S1 |
| 10 | A continuation can block the input that finishes it (consumption of the answer, consecutive offers, a host answering a transferred roll) | S1 |
| 11 | R-step's paid gate contradicts the promise that Bag, Map and rolls work while the text provider is down; outcomes of an unreached gate for earned rewards and tapped rolls | S6 |
| 12 | Cast's reservation, rulings and overrides, and session-zero content cross R-step without an assigned transaction | S6 (session zero: S5) |
| 13 | Private work can exhaust gate calls, attempt bytes and outbox room public play needs; recipient identity across Continue and `Host` output after an acting-host change | S10 |
| 14 | Continue on text is missing from the controls served while paused; host choices during a pause; browser cutoff for stale frames | S3 |
| 15 | A blocked parked operation can strand an unaffected hero of the same group; regrouping changes the fence a shown offer depends on | S11 |
| 16 | The clock advance's relation to the base action, entries between the two commits, staged effects of earlier due effects, and which `Fired` records survive a failed gate | S8 |
| 17 | `NoReadingStands` played as an act needs an explicit unvoiced outcome; enumerate lifted semantic callers and prove the old whole-string and word checks are removed | F4 |
| 18 | Required playout can end on the server but not in the browser; replay bounds on a new epoch; which display advances the plan; no double playback on a phone mirror | S2 |
| 19 | The picture gate's denominator: numeric value for misses, eligibility from the first server receipt, a workload meeting the minimum count for every flip | S7 (workloads: S14-S17) |
| 20 | Drain retries can disagree with the host's durable `Drained`; a drain arriving after a committed End; lobby and preparing cases | S12 |
| 21 | Production routing and readiness tests admit a false positive: bind the allowlist to method, route, listener and credential; test `/tv` redemption and both frame roles with the packaged client | F6 (with placement H3) |
| 22 | Slices first-use contracts before their owners: the NPC disclosure test before S4, `Done` in S1 and S3, a handshake abort in S3 before S5, A1's paid Continue turn | S1, S3, S5 (each removes the early use or moves the case to the owner) |
| 23 | Retirement of media paths that bypass `media_library`; the release boot file by manifest id; `safety` vs `safety_profile` naming and the newer profile in the heartbeat | S2 (S5 for boot and profile) |
| 24 | Parity's `speech` and `visibility` artifacts and per-follow-on outcomes; per-item telemetry with stable correlation; a parent span that names the seat | F0 (telemetry: S2) |
| 25 | The combat handoff needs a durable record with sides, positions and surprise; End needs a bounded end-screen window before credentials close | S6 (end screen: S3) |
| 26 | The dice input's encoding (`RunOpId ‖ die index`) is undefined; placement still cites runner round 8 | F3 (placement: its owner) |
