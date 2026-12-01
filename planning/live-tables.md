# Live tables: staff seeing and repairing the games that are running

Slice note, admin controls phase D (the "unstick a table" item of `planning/admin-controls.md` section 9).
Governs: `planning/hosted-placement.md` (sections 0.1, 1.1, 2.0, 2.5, 2.8, 6.1-6.5, 9, 11), its D0 note
`planning/placement-slices/D0-directory.md`, `planning/admin-controls.md` sections 2, 3, 4 and 8,
`planning/privacy-compliance-review.md`, `planning/observability.md`, `planning/coding-style.md`. Owner request
2026-12-01: "managing the instances of the game running in the world and observing it". Revision 2 after a
critic review (round 1: Stop now became an intent, Close handles every phase itself, health from real columns,
one layer for health, sort and filter, a fleet header, alert and policy claims corrected); revision 3 after
round 2 (health limited to live rows where it reads an intent, Crashed without a sliding window, a stopped table
fenced from re-placement in the database, Close replays only its own operation, Start refused during a stop,
search by session reaches any session); revision 4 after round 3 (D1 and D2 migrations split, `table_clear_intent` keeps the CHECK, every release under a `stop` is `staff_stopped`, wake goes through entry).

## 0. Where things stand

- **Built:** the placement directory (D0; migrations 0084, 0086; `df_hosted::table_placement`). One row per
  placement (`df_runtime.table_host_placements`: state, desired process, intent, generation, machine and slot,
  `revision`, release cause, `ended_outcome`, `ready_at`, `last_heartbeat_at`, `last_observed_at`); per session
  the presence clock (`last_phone_seen_at`, `opened_at`), funding state and command list, Start decisions (with
  their `roster`), the first end cause; the queue (with `blocked_reason`); the placer lease (`holder`, `epoch`,
  `lease_until`). Reads: `table_view(session)` and `table_live(epoch)` (the placer's rebuild read, with the
  claimed fence and invocation id). No read exists for operators (D0 gaps: "a diagnostic view is a follow-up").
- **Not built:** the placer loop (R1, `df-runner/src/placer.rs`), the portal adapter that opens the directory
  and projects `PlacementView` (A1), and the lifecycle (L1). Hosted Play now runs the stub `HostedPlacement`,
  which never places a table. In hosted there is nothing running to manage yet; the preview's `FakePlacement`
  has every scripted state.
- **No table alert exists.** The production rules `SessionStuck`, `NoFreeRuntimeSlot`, `LeaseRenewalFailing`
  watch the legacy runtime's metrics, which table placement does not emit, and the "operator alert" for an
  `Unknown` unit (hosted-placement 6.4) has no rule. Tracked as a gap (section 7, D3); until then the console's
  fleet header (2.1) is the visible signal.
- **The rule this note keeps:** the placement row and its one reconcile loop own a table's process, route,
  funding and End (hosted-placement 0.1, 1.1). A staff action never writes a field the loop owns
  (`desired_process`, `desired_seq`), never kills a process and never moves money: it records an intent or ends
  a session with no live table, through directory functions, and the loop carries it out.

## 1. Scope

In: a **Live tables** console page with a fleet header and a table detail page (D1); staff **Restart**,
**Stop now** and **Close the session** (D2). Out, with the reason:

- **Game content.** No transcript, speech, character sheet, private view, roll, picture or player name is shown
  or logged. The console sees a table's state, never its game. Watching a game is not designed (section 8).
- **Raw process or slot control** (stopping a unit the directory calls `Unknown`, freeing a slot, draining a
  machine). These need the supervisor protocol (R0) and the loop (R1): phase D3, a revision of this note after
  R1 lands.
- **Funding repair.** A stuck command is commerce's to retry (D0 decision 6); the console shows it.
- **Queue entries.** The promotion pass settles stale entries (D0 decision 4); the console shows them,
  including a blocked one.
- **Put to sleep.** The idle drain may be refused by presence; Stop now covers the need.

## 2. What staff see (D1)

### 2.1 The fleet header

Computed in SQL over **all** rows (never from the bounded list): the placer lease (holder, `lease_until`, and "loop not running" when it has lapsed: every
row's health is then stale and no request will be carried out, said in words above the list); per machine,
slots used of `max_table_hosts`; the queue (length, oldest wait, entries blocked and why).

### 2.2 The list

One row per open session that has a **live placement row**, a **queue entry**, or **no live row, no queue entry
and a newest row released with a crash cause** (any cause but `clean` and `staff_stopped`), with no time window:
a table the loop gave up on stays listed until someone acts. Sessions asleep (`clean`), stopped by staff and
never-ready lobbies are not listed; an **exact session id search calls `table_operator_detail` directly**, so
staff reach any session, listed or not (that is how they find a stopped table to Close). Columns: campaign
and host account (masked email, linked to the console's account detail; names come from the console's existing
account and campaign reads, never the directory); health (2.4); phase and funding state; up since (`ready_at`),
last heartbeat, last phone seen; machine and slot, generation, `revision`; unclean releases in the window;
queue position or blocked reason.

The read is **bounded and whole**: the directory returns every such session, at most 500 (the reference load
is 100 concurrent campaigns, `service-operations.md` "Proposed workload"), with a `truncated` flag. The adapter
computes health, sorts (worst health first, then oldest up-since) and filters (health, phase, an exact session,
campaign or account id) in Rust over that set, so filtering never meets a page boundary. Truncation is said on
the page ("showing 500 of more; search by id"). The page refreshes on demand and every 15 s while open; a failed
read keeps the last rows and says "not refreshed since hh:mm", never an empty list.

### 2.3 The detail

For one session: the list row; every placement row of the session (generation, requested, ready, released,
release cause, ended outcome); the standing intent, its kind and age (`intent_at`, section 3); `restart_pending`;
the newest Start decision (state, attempt, abort reason) and, after Start, the seated count from its `roster`;
the funding command list (seq, operation, state, attempts, age; no amounts); the session's end cause. Presence is
"last phone seen" only: per-phone presence is the host's (hosted-placement 1.1). Ids to paste into the telemetry
review: session id, placement ids, the standing `intent_id` (hosted-placement 11's events carry them). Spending:
a link to the host account's operator ledger; no per-session total. Staff actions (D2) sit in an Actions panel as
on the account page (admin-controls section 8).

### 2.4 Health (a closed list, computed in Rust)

From the row and the **database clock**, returned by the read as `now_ms`, so the portal's clock never decides.
Thresholds are placement settings this slice reads first, so it sets them (hosted-placement section 9, config
row): `heartbeat_interval` 15 s (2.0), unresponsive after `3 * heartbeat_interval` (2.8), `drain_deadline`
60 s (6.2), `restart_budget` 3 in a `restart_window` of 10 minutes (2.0). They live in `TablePlacementSettings`;
the fake reads the same struct. `restart_window` is a new key, added to hosted-placement section 9's config row by D1;
`health_interval` is 5 s (2.0).

| Health | When (first match wins) |
| --- | --- |
| `LoopDown` | the placer lease has lapsed (every row) |
| `Unresponsive` | state `ready`, and `coalesce(last_heartbeat_at, ready_at)` older than `3 * heartbeat_interval` |
| `Stopping` | a live row whose intent's `intent_at` is older than `drain_deadline` |
| `Crashed` | no live row, not queued, newest row released with a crash cause more than `2 * health_interval` ago (the loop re-places within one pass, so a session still unplaced after two was given up on: budget spent, or a refusal) |
| `WaitingOnFunding` | a pending funding command (age shown) |
| `Restarting` | a live row with `restart_pending`, or no live row and a crash release younger than `2 * health_interval` |
| `Starting` | state `placing` or `routing`, or queued (a blocked entry says so in its row) |
| `Draining` | a live row in state `draining` or `releasing`, or with an intent younger than `drain_deadline` |
| `Running` | state `ready` with a fresh heartbeat and no intent |

Every row the list holds matches one rule (a session in the list either has a live row, a queue entry or a crash
release); the D1 test enumerates the combinations.

### 2.5 The read

A new migration adds two `SECURITY DEFINER`, `STABLE` functions, executable by `df_table_placer` only (D0's
exact-grant test gains them), taking no epoch and changing nothing:

- `table_operator_list(p_limit int, p_crash_window interval)`: the fleet header and the rows of 2.2.
- `table_operator_detail(p_session bytea)`: the rows of 2.3.

Both return **no token digest, key root id, port, control port, fence or invocation id**, and `now_ms` from
`clock_timestamp()`. The directory client gains `operator_list` and `operator_detail` with closed types
(`OperatorFleet`, `OperatorTableRow`, `OperatorTableDetail`) reusing `TableState`, `Intent`, `ReleaseCause`,
`FundingState`, `DecisionState`.

### 2.6 The port

`app_api::ports::OperatorTables` (df-portal), beside `TablePlacement`: `list(caller, filter)`,
`detail(caller, session)`, and in D2 `act(caller, session, TableAction, request)`. Adapters: hosted over
`TablePlacementDirectory`; the fake over `FakePlacement`'s sessions. **Hosted answers `Unavailable` ("live tables
are not connected") until A1 opens the directory in the hosted composition**; it never returns an empty list for
"not connected". What players see (`PlacementView`) is shown by the projection the session page uses: the
fake's today, A1's in hosted. Wire types in `df-account-app` (`wire::{TableFleet, TableRow, TableDetail,
TableHealth}`); `PlacementView` is reused, not copied.

Capability: new store capability **`TableInspect`** (18) gates both reads (`SessionInspect` stays the web
session one). Viewing writes no audit row, as the account detail. The roles file gives it to `support` and
`admin`.

## 3. Staff actions (D2)

Every action follows admin-controls section 3 (replay, refusals before the code, the code, the effect idempotent
by operation id, consume and audit). New store capability **`TableControl`** (19; grant CHECK and
`OperatorCapabilities` limit to 19), given to `admin` only. Audit target
`OperatorAuditTarget::RuntimeSession(session)`; the action's account (self/staff refusal, staff lock, hourly cap)
is the session's host account. Stop now and Close count toward the hourly cap. None is reversible: after Stop now
a manager may wake the table (`open_table`); Close is final.

**The epoch.** Every state-changing directory function takes the placer epoch (D0 decision 1). Staff effects use
exactly the path A1 gives the manager's `restart_table` and `open_table` to reach the directory; this note
depends on A1 for it and adds no second way to obtain an epoch.

| Action | Offered when | Effect | Players see | Audit |
| --- | --- | --- | --- | --- |
| **Restart** | a live row in `ready`, no intent at or above `restart`, no `ended_outcome` | the directory calls A1 makes for the manager's `restart_table` (intent `restart`, `restart_pending`; L1 drains, force-stops after `drain_deadline`, places the next generation) | "Restarting", then the table | `TableRestarted` (35) |
| **Restart** | `Crashed` (no live row, budget spent) | new `table_staff_replace(epoch, session, operation)`: `table_replace` without the budget check (it re-enters through `table_enter` as the campaign's active host member, refused `cancelled` when there is none). The portal refuses `host_suspended` before the code when the host account is suspended | "Starting", then the table | `TableRestarted` (35) |
| **Stop now** | a live row not `released`, no `ended_outcome`, no intent at or above `stop` | new intent **`stop`** through `table_begin_intent` (rank `end > cancel > abandon > stop > restart > idle`; it clears `restart_pending`; `table_start` refuses `table_closing` while it stands, as for `cancel` and `end`). L1 drains it as an `idle` drain (the host contract is unchanged); a clean `ended{idle}` releases `clean` (Asleep, by hosted-placement 6.2's "whatever the intent now reads" rule); a refusal by presence or no `ended` within `drain_deadline` force-stops, observes `gone` and releases with the new cause **`staff_stopped`**, also when the owner lease lapsed meanwhile (never `lease_expired`), and L1 never calls `table_clear_intent` on a `stop`. **Never re-placed, enforced by the database:** `table_replace` and `table_staff_replace` refuse `stopped` when the session's newest row carries intent `stop`; only a manager's wake (`open_table`, a new generation) brings the table back | `Asleep`: the manager can wake it; unsaved play is lost, as in a crash | `TableStopped` (36) |
| **Close the session** | an open session with no live row and no committed End | new `table_staff_close(epoch, session, operation)`: the abandon branch of `table_session_end` without the presence check, for any open phase (lobby included): refuses `table_live` and `end_committed`; resolves a queue entry `cancelled` instead of refusing `wake_queued`; then the common tail (abort live decisions without a revert, as abandon does, the close command settling them; close segments; phase `ended`; the end row with the new cause **`staff_closed`** and the operation id; the funding close command). A session already ended answers `replayed` only for the same operation, otherwise `already_ended{cause}` (audited `Refused`; the page names the cause) | `Stopped{Closed}`: "Closed by support." | `TableClosed` (37) |

Ending a game in play is two audited steps: Stop now, then Close. Each confirm step says what is lost (Stop now:
play not yet saved; Close: cannot be undone).

**Applied means requested.** The audit row's outcome is `Applied` when the intent or the end is durable; the
detail page then shows `Stopping`/`Draining` and the release. A request the loop has not finished after
`drain_deadline` shows `Stopping` with its age.

**Before the loop exists** (hosted, until A1, R1 and L1): `act` answers `Unavailable` before the code is used
(nothing recorded). The fake executes all three in the preview, including the forced path.

**D1's migration:** `intent_at timestamptz` on the placement row, with a CHECK
`(intent = 'none') = (intent_at IS NULL)` and a backfill of `requested_at` for existing rows with an intent;
`table_begin_intent` sets it whenever it stores an intent (a higher one replacing a lower one included) and
`table_clear_intent` clears it with the intent; a release keeps both, as it keeps the intent today;
`table_operator_list` and `table_operator_detail` and their grants.

**D2's migration:** `intent` CHECK, `table_begin_intent`'s accepted list and `table_intent_rank` gain `stop`; `table_start`'s `table_closing` refusal gains `stop`;
`table_replace` refuses `stopped` as above; `release_cause` gains `staff_stopped`; `table_session_ends.cause`
gains `staff_closed` and the table gains `operation_id bytea` (NULL for the ends the existing functions record);
`table_replace`'s budget count and D0's crash rules exclude `staff_stopped` (a staff stop is not a crash);
`table_staff_replace` and `table_staff_close` and their grants. **L1** releases every non-clean release of a row
whose intent is `stop` (forced, lease lapsed, or a unit that exited by itself during the drain) as
`staff_stopped`, so a stopped table never shows `Crashed` with a Restart that would refuse. **A1** must wake a
table through `table_enter`/`table_queue_enter` (a new generation), never `table_replace`, or a stopped table could
never be woken. Client: `Intent::Stop`, `ReleaseCause::StaffStopped`, `SessionEnd::StaffClosed`; D0's test comparing
every cause with the constraint learns both. Wire: `StopReason::Closed` (terminal) in `df-campaign-wire`, which
the session page's projection gives for `staff_closed`. Runner: a booted head of a `staff_closed` session ends
with `EndCause::Drained` ("the platform drained the table", `df-campaign/src/table_link/status.rs`), set where
the descriptor is built. The same change edits hosted-placement: the `stop` row in the 2.0 and 6.5 tables, the
exception in 6.2 (it "does not force-stop a responsive table", except a staff `stop`), and the rank in 6.5 and D0
decision 12. `StopReason::Closed` is wired fully: `is_terminal`, no offered action, the session page's stopped
copy ("Closed by support."), the key test.

## 4. The suspension gap

Admin-controls section 4 leaves a running table to a suspended host. D2 closes it by composition: the console
account detail shows "Hosts a live table" with a link to its detail, and the suspend confirm step says "Their
table keeps running: stop it from Live tables." A suspended host cannot wake a stopped table (waking needs a
signed-in `can_manage` caller), and staff Restart of a `Crashed` table refuses `host_suspended`.

## 5. Pages

Console nav gains **Live tables** (with `TableInspect`). The header, list and detail follow the console's
existing patterns (`view/admin/parts.rs` `data_table`, the confirm step of `view/admin/actions.rs`), new file
`view/admin/tables.rs`. Health is a pill with a word, never colour alone. English copy in `copy.rs`, as the rest
of the console.

## 6. Observability

Reads: the console request span, no per-row events. Actions: the staff action span and audit line, the
directory's `hosted.table_placement_failed` on a failed call; L1's `PLACEMENT draining|released cause=` and the
session-end events carry the staff operation as `intent_id`, so a request can be followed to its release. Measure:
`staff_stop_to_released_ms` (from `intent_at`). No event carries a player's content, name or email.

## 7. Phases and acceptance

**D1 (read)**: migration (`intent_at`, the two read functions, grants), client reads, settings, `TableInspect`,
`OperatorTables::{list, detail}`, hosted adapter (`Unavailable` until A1) and fake, console header, list and
detail, the account-detail link. Acceptance: real PostgreSQL tests of both functions over rows in every state,
the 500 bound and `truncated`, and that neither returns a column outside an allowlist; health on a controlled
clock for every row of 2.4 and its order, including a NULL heartbeat, a lapsed placer lease, a released row that keeps its intent, `intent_at` reset when a higher intent replaces a lower one, and a crash
release older than any window still listed `Crashed`; the exact session search over an unlisted session; the role's exact
grants; portal tests for capability and `Unavailable`; app state and view tests; browser at 1280 and 375 px over
the preview's scenarios (ready, unresponsive, queued, asleep, crashed).

**D2 (act)**: the section 3 migration, `TableControl`, audit codes 35-37 (CHECKs widened to 1..37) with their
console `AuditAction` variants, `OperatorTables::act`, the fake's execution, confirm steps. Acceptance: each
action's refusals (capability, self or staff host, cap, code, state not offered, `host_suspended`, `stopped`), replay without
a code, a crash between effect and audit; directory: `stop` ranks and clears `restart_pending`, is refused over an
`ended_outcome`, `staff_stopped` is excluded from the budget, close refuses `table_live` and `end_committed`,
resolves a queue entry and queues the funding close, answers `already_ended` over another End, `table_start` is
refused during a `stop`, both replace functions refuse `stopped`, every function replays by operation id and
refuses a stale epoch; hosted `Unavailable`; browser: each action at 1280 and 375 px in the preview. **L1 owns** (tested there):
the `stop` drain, its forced path, a lease lapsing during it (released `staff_stopped`) and
"never re-placed".

**D3 (after R0 and R1)**: `Unknown` units, machine drain, the table alerts (heartbeat, `Unknown`, lapsed placer
lease, crash budget), alert links into the console.

## 8. Owner decisions

1. **Watching a game: not designed.** Seeing any game content would need the consent of every player present
   (a guardian's for a child account), not only the host's, its own audit row and an on-screen notice, under
   `privacy-compliance-review.md`. The console shows state only.
2. **Player wording after Close.** Recommended: "Closed by support." on the session page, nothing more.
3. **Who gets the capabilities.** Recommended: `TableInspect` for `support` and `admin`; `TableControl` for
   `admin` only.

## 9. Interfaces to record when built

`df_runtime.table_operator_list`, `table_operator_detail`, `table_staff_replace`, `table_staff_close`, the
`stop` intent and `intent_at`; `TablePlacementDirectory::{operator_list, operator_detail, staff_replace,
staff_close}` and their types; `Intent::Stop`, `ReleaseCause::StaffStopped`, `SessionEnd::StaffClosed`,
`StopReason::Closed`; `TablePlacementSettings` members read here; `OperatorTables` and its fake; console routes
`GET /app/api/admin/tables`, `GET /app/api/admin/tables/{session_id}`, `POST
/app/api/admin/tables/{session_id}/{restart|stop|close}`; `OperatorCapability::{TableInspect, TableControl}` and
the console capabilities; audit actions 35-37 and their console `AuditAction` variants. Each gets its
`planning/built-interfaces.md` entry in the change that adds it.
