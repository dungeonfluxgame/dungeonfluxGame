# Hosted placement: one df-table-host per session

Date: 2026-11-29 (revision 6, after the round 7 adversarial verdict; one reconcile loop)
Status: design for #1833, and how it serves #1832 (play page links), #1836 (signed session links), #1837 (HTTPS
routing) and #1838 (provider keys from the service). Nothing below is built. Names marked **(proposed)** are not in the
tree and are not frozen; section 9 says which slice freezes each and lists it in `planning/built-interfaces.md`.

Governs: milestone *Website to first scene* (#1864), launch decision #1823. The owner's placement decisions are in
`planning/pre-combat-play.md`, block "Hosted placement", and are **settled** (section 10). Read with
`planning/in-host-runner.md` (A13 Start and the production surface, A2 paid calls, A1 the campaign root, A5 safety, A7
controls, pause and drain, S5 Production Start, S12 Presence) and `commerce-service.md` (`claim_dispatch`). This document
names those dependencies and designs none of them again.

## 0. Summary

### 0.1 The shape: one owner, one loop

**The portal's placement row and one state machine are the only durable owner** of slot, route, funding command, End
and takeover state. Everything outside PostgreSQL is an **idempotent executor that reports what it observed and never
decides**: the supervisor (processes), the edge applier (routes), commerce (funding), the directory functions (owner
fence) and the host (the game). One **reconcile loop** (2.0) compares desired with observed for each placement and
repeats a request until they match. Acceptance, takeover, nginx acknowledgement, refused funding, a provisional versus a
committed End and crash recovery are all the same loop, not separate protocols.

### 0.2 The path

```text
Stage 0, "open the table" (portal; can_manage; idempotent on OperationId)
  queue entry (+ lobby-reservation command) -> place -> the loop starts the host -> host booted (AwaitingClaim)
  -> claim -> fence delivered -> host ready -> route applied -> probes -> links shown (#1832)
  phones scan the QR, join, make heroes and prepare the opening (session zero), inside the host
Stage 1, "Start" (the host's or acting host's phone; A13; #1849)
  host: prepare -> start_requested{prepared, party} -> portal: table_start (blockers over the PRESENT party, freeze,
  lobby -> preparing, durable decision, run-funding command) -> start_granted | start_refused
  host: Start commit -> Activation{Starting}; activated{run_generation, grant_id} -> portal: table_session_activate
  (preparing -> active), acknowledges -> host commits Activation{Active}; play opens
```

Two stages because the portal's Start transaction (`df-hosted/src/campaign_sessions.rs:168-198`) needs a current owner
fence and phase `lobby`, and a fence exists only after a placement is claimed. Session zero spends credit before Start
(A13), so stage 0 takes a commerce **lobby reservation**; Start opens the run's funding.

### 0.3 Facts verified in the tree

`Campaigns::start_session` (`df-hosted/src/campaigns.rs:284-290`) drops `StartOutcome::Blocked`; the route
(`campaign.rs:332-355`) drops the `OperationId`. Start blocks on **all** seated members and requires the roster to equal
them (`lobby.rs:365-420`, `campaign_sessions.rs:148-197`); `open_session_funding` has its own transaction and
`host_funding::open` refuses a closed session; `session_started` only freezes the lobby; **nothing moves a session to
`active`** (`0016`); `cancel_host_lobby` is lobby-only (`0031:262-286`). The portal returns no links
(`ports.rs:313-335`, `campaign.rs:661-721`, `play.rs:78-89`). `df-runner` has `RuntimeLauncher`/`LaunchError`/`RuntimeSpec`
(`Clone+Debug+Eq`). The directory: `claim` accepts only a `placing` owner; **`renew` and `fence_current` refuse an expired
lease** (`0016:85-98`, `0015:417-434`); `place` can supersede an expired owner without checking a process exited
(`0015:749-787`); `renew` can roll meter segments (`0016:63-71`). The production host: no developer API, engine installed
by the dev router (`server/dev_api.rs:318-320`), no TV page or canvas, `PLAY_ROOM` open with names
(`seat/routes.rs:121-150`), keys from the environment, room code the host's, `FRAME_WAIT` 25 s, media links checked by
file and expiry only, an **inline** boot module (`index.html:7-16`). Portal cookies are host-only `__Host-`
(`security.rs:20-47`); `df_observe::begin` and `record_audit_line` are the instrumentation path.

### 0.4 Joint contract with `in-host-runner.md`

Runner: binding flags, `prepare`, `Prepared`, `StartPending`, `Starting`/`Active`, the outbox, **Start authority (host or
acting host, owner decision, checked at serve and in the commit's `host_revision` fence; the portal does not re-check the
initiator)**, pause causes, drain with its intent kind, the production allowlist, the scan port (S6), the safety profile
(A5). Placement: descriptor fields (T0 declares them), transport, session transitions, routes, funding and the
supervisor. Paid calls: **the runner's A2 attempt table and commerce's `claim_dispatch` contract are the whole
contract**; placement only carries `dispatch_claim`, `dispatch_inspect` and `dispatch_result` between host and service
(5.2).

### 0.5 Accepted limits, recorded deviations

- **Keys in the host** (owner Q1): a compromised host can send calls the service never permitted; the service still
  records permitted calls and their liability. The egress dispatcher is later hardening.
- **Native processes** (owner Q2): one uid and one systemd slice per session; files separated by permissions.
- **Origin isolation**: the portal and **every table** are separate browser origins (4.1).
- **Transport and storage** (owner decisions): the game uses the frame **long poll**; no WebSocket and no gRPC-over-
  WebSocket bridge (`AGENTS.md`, `rpc-transport.md`), deferred to #1955. The campaign root is files until #1841
  (`pre-combat-play.md`); placement metadata, phases, funding and permits are in PostgreSQL.
- **Issue text to change (coordinator)**: #1837 asks for `https://<domain>/tv/<session>` and WebSockets; this design serves
  `https://<session>.<table_domain>/tv` and `/play` and defers WebSockets (the owner confirmed both).

## 1. The placement owner

### 1.1 Owners

| Concern | Owner |
| --- | --- |
| slot, route, funding command, End, takeover, intent | the **placement row** and the `table_*` functions (2.5) |
| processes of every slot | `df-table-supervisor` (root): an executor, 1.2 |
| route snapshot | portal writes data, `df-edge-apply` (root) applies it, 4.2 |
| lobby, Start, runner, pause, presence | the host |
| entitlement, funding, party freeze, permits | portal and commerce |

### 1.2 The supervisor: an idempotent executor

`TableLauncher` (proposed, `df-runner/src/table_host.rs`) is a new port beside the old `RuntimeLauncher` (whose
`RuntimeSpec` cannot carry a secret): `apply(&TableHostSpec, StartSecrets)`, `observe(&TablePlacement)`, `stop`,
`forget`, with closed `TableLaunchError { cause }` and `UnitState`. Adapters: `SupervisorLauncher` (production) and
`DetachedLauncher` (local, 7.2).

**`df-table-supervisor`** (proposed, a `df-runner` binary, a root service) listens on `/run/dftables/supervisor.sock`
(0660, group `dungeonflux`, `SO_PEERCRED` checked). Calls: `Epoch(e)`, `Apply{placement_id, desired_seq, desired: run|stop,
spec: {slot, generation, campaign, revision, placer_epoch}, descriptor frame}`, `Observe{placement_id}`, `Forget{placement_id,
ingested_through}`, `Erase{campaign, generation}`. It **refuses a `placer_epoch` below the highest it has seen** and derives
every path itself (`campaign` is 32 hex, `revision` a release name).

- **Journal and replay.** On `Apply` it writes the request **with its whole spec** (no secret) to its root-owned state
  file, then runs an **ordered list of idempotent steps from the top, every time it is called or restarted**: seed the root
  if absent (release-manifest `seed` list, digest-checked), chown it to `dftable<n>` (0700), start the placement's
  transient unit if it does not exist, deliver the descriptor, and for `stop`: stop the unit, wait inactive with no
  job, chown back to `root:root`, hand off the spool. `Apply` **returns at once with `accepted`**; completion is read with
  `Observe`. Because the steps are idempotent and the spec is journaled, a crash with `accepted` and no unit, a pending
  job or a partial delivery simply resumes. A partial or missing descriptor is never persisted: the host reads EOF and
  exits `DescriptorRejected`, which `Observe` reports; the portal, which can rebuild the descriptor from the row and its
  credential source, repeats `Apply`. **A stale `Apply` or `stop` cannot touch a newer invocation**: the unit name embeds
  the placement (`df-table-<slot>-<placement8>`), and an older `desired_seq` or epoch is refused.
- **Observed state** `{placement_id, applied_seq, step: seeding|launching|running|stopping|gone, invocation_id,
  exit: Some{code, cause}, started_at}`. The **exit code and cause are kept in the journal until `Forget`**, so an early exit
  survives supervisor death and transient-unit cleanup. The unit is run as `systemd-run --pipe --wait ...` by a background
  task (not the `Apply` reply) with `User=dftable<n>`, `Slice=df-table-<slot>.slice`, `MemoryMax`, `MemorySwapMax=0`,
  `LimitCORE=0`, `NoNewPrivileges`, `ProtectSystem=strict`, `PrivateTmp`, `ReadWritePaths=<root>,<spool>`, running the
  placement's pinned release binary with `--quiet`; **the descriptor goes from memory to the child's stdin**, never to a file,
  FIFO or environment. After a supervisor restart the unit keeps running (the host ignores a closed terminal).
- **"Gone"** is `step = gone` for that placement: unit inactive with no job, root back to `root:root` by file descriptor
  with `O_NOFOLLOW`, single filesystem, refusing symlinks and entries owned by another uid (`fs.protected_hardlinks=1`,
  `fs.protected_symlinks=1`). The portal frees slot, port, route and root only on an observed `gone`; a lapsed lease or an
  unanswered probe is never "gone", and a host is never stopped just because `/control/status` is unreachable.
- **Erasure and restore.** The supervisor is the only code that touches the root, so `Erase{campaign, generation}`
  (accepted only for a campaign whose row is `released`) deletes the root and its derived media and records the **erasure
  generation**; `Apply` refuses a campaign whose generation is higher than the placement's. The portal's
  `table_campaigns.erased_generation` is set by the retention flow and re-applied **before any placement after a restore**
  (`table_queue_enter` refuses an erased campaign), so a restored database cannot resurrect an erased root.
- **R0 proves on staging** before R1: `systemd-run --pipe --wait` with these properties delivers a 64 KiB frame on
  stdin; killing the supervisor leaves the unit running and re-adopted; a closed pipe does not stop the host; a crash at
  every step resumes; a stale epoch is refused; two slots are isolated by uid and mode. **If any fails this section is
  redesigned and re-reviewed; there is no fallback that puts secrets in a file** (owner Q1). R0 also freezes the
  supervisor and edge-applier protocols (section 9).

### 1.3 Slots, ports, the campaign root, limits, queue

- **Slot** `n` in `0..max_table_hosts` (owner placeholder 4); player port `table_base_port + n`, control port
  `table_control_base_port + n`, both `127.0.0.1` (`--bind`, `--control` are new host options).
- **Campaign root** `/var/lib/dungeonflux-tables/campaigns/<campaign>/` (A1's root plus the `--playground` tree): `root:root`
  0700 at rest, owned by the running slot's user while placed, never touched by the portal, **kept for the campaign's life**
  (owner Q4); only campaign deletion or erasure removes it (`erasure-retention-policy.md`; `Erase` above).
- **Limits**: one placed session per account and one live table per campaign (owner Q3, Q6), unique partial indexes on
  plain columns (2.5).
- **Queue**: a row in `table_placement_queue` (no foreign key to `placements`); entry takes `pg_advisory_xact_lock` and
  counts (`max_waiting_placements` 16); a freed slot promotes the head in the transaction that runs `table_place`.
  Promotion needs: session phase in the **open phases `lobby|preparing|active`** (used everywhere), campaign active, caller
  still `can_manage`, funding admitting it (2.5: a `lobby` session needs its reservation applied and unexpired, a
  `preparing` session its run-funding command applied or pending as a granting decision, an `active` session none). A stale
  head is deleted with a terminal result; after `placement_wait_limit` (10 min) with `capacity`. Terminal results live in
  `table_operations (session_id, operation_id, result)`, the single owner of `OperationId` replay.

### 1.4 Role, directory exclusion, secrets

Role **`df_table_placer`** (owner Q-A) holds **only the `table_*` definer functions**, never `place`, `claim`, `renew` or
`release_*`; those functions call them. `table_renew` calls `renew` with `p_progressed := false, p_roll := false`, so **no
meter segment is opened or rolled for a table** (owner Q8; D0's real-finance fixture asserts zero time-meter debits over an
idle hour, while already-dispatched work still settles). `table_worker_register` keeps the worker row `table-<machine>`.

**One live table (owner Q6)**: `table_campaigns (campaign_id, erased_generation)` marks hosted campaigns. `table_queue_enter`
inserts into it **under the campaign's `campaign_owners` row lock** and refuses unless the owner is `released`, or its lease
expired for longer than `legacy_grace` (twice the longest lease; the fence already stops an expired legacy owner writing).
The migration `CREATE OR REPLACE`s legacy `request_placement` (which now also takes the owner lock) and `place` to refuse a
campaign in `table_campaigns`, deletes any legacy `placement_requests` row at entry, and the hosted path uses an internal
`place_table`. **Physical stop**: the legacy df-tools runner is not installed on a table machine (a deploy fact recorded by
`df-hosted admin table-cutover`, which also checks the rows); a legacy job accepted before the cutover can no longer commit
once its lease expires, which `legacy_grace` waits out.

**Derived secrets**: the portal holds a **list** of roots `[{root_id, key}]` (5.1) and derives per placement, with distinct
labels, `placement_token` (its digest is what `place_table` stores), `callback_token`, `control_key`, `edge_token`; the
`link_key` is per **session and link generation** (3.2). The edge token is also written to the edge data file and the
generated edge configuration (`root:nginx` 0640, kept only while the route exists, per placement, so rotation is a new
placement). A root is retired only when no unreleased placement, no non-ended session and no session with an unsettled
attempt names it, so a released placement can still authenticate its settlements.

## 2. The handshake

### 2.0 The reconcile loop

Each placement row has **desired** fields and **observed** fields; the placer's loop (every `health_interval` 5 s and on
any event) compares them and issues the next idempotent request, whose id is `(placement_id, kind, desired_seq)`. It never
holds state of its own: after a crash or takeover the loop is simply run again from the rows.

| Kind | Desired (the row) | Executor and request | Observed | Repeats until |
| --- | --- | --- | --- | --- |
| process | `desired_process = run|stop`, `desired_seq`, spec | supervisor `Apply` | supervisor `Observe` (`step`, `exit`) | `running` / `gone` |
| claim | state `placing` and host `AwaitingClaim` | `table_claim` (idempotent per placement) | claimed fence on the row; heartbeat answer delivered | host `ready` |
| route | row in `routing|ready|releasing` | edge data snapshot | `applied.json` and the **live generation** (4.2) | version live |
| funding | the next unapplied command of the session | commerce `(session, seq, op)` | command `applied|refused` | applied or terminal |
| session | decision/intent not yet reflected in `table_sessions` | `table_session_activate`, `table_session_end`, `table_abort_start` | session phase | phase matches |
| lifecycle | intent set | `POST /control/drain` through the heartbeat | `ended{outcome}` or observed exit | `released` |

**Takeover** is the same loop: the new holder of `table_placer_lease` takes a new `placer_epoch`, runs
`table_takeover(epoch)` (**one transaction that re-stamps every non-released row with the new epoch**), sends `Epoch(e)`
to the supervisor, writes a fresh full route snapshot and runs the loop. The row holds everything needed to rebuild a
placement (slot, ports, campaign, **pinned revision**, generation, phase, owner fence, intent), so nothing is reconstructed
from a process. **A running host whose observed identity matches the row is re-attached; one that does not is `Unknown`
and never stopped by the portal.**

**Lease expiry and sustained outages** are loop rules: a `placing` row whose lease lapsed and whose owner is not `serving`
is stopped and re-placed; a `serving` row whose lease expired is stopped, observed `gone`, and re-placed for the session's
**real open phase**; `table_claim` returns a stored fence only while the owner lease is unexpired. A host fences itself
when `lease_until - lease_safety_margin` (30 s) passes. With `owner_lease` 300 s and a renewal each `heartbeat_interval`
(15 s) a portal outage up to about 255 s needs no restart; players see "reconnecting" past 120 s (the member lease) and the
20 s paid-work window.

**A unit observed `gone` while desired is `run` is re-placed automatically** (to read its head: this finishes a committed
End or an interrupted Start, A13) at most `restart_budget` (3 in 10 minutes); beyond it the page shows `Stopped{Crashed}`
with the manager's `restart_table`.

### 2.1 Stage 0: open the table

`Campaigns::open_table(who, session, operation: OperationId)` (**proposed**; stored in `table_operations`) is idempotent and
requires `can_manage` and `host_credit_readiness != Some(false)`:

1. `table_queue_enter` (marks the campaign hosted, 1.4; for a `lobby` session inserts the `open_lobby_reservation` command in
   the same transaction), then the queue, then `table_place` in one transaction: slot compare-and-set, `place_table`
   (owner `placing`, `placing_lease` 120 s) and the row.
2. The loop's process request starts the host, which boots, takes `head.lock`, opens store and engine **without touching the
   campaign head**, and reports `AwaitingClaim`.
3. `table_claim` makes the owner `serving` (lease `owner_lease` 300 s) and stores the claimed `{recovery_epoch, claim_seq}`
   on the row in the same transaction; the fence reaches the host in its next heartbeat answer (the host heartbeats every
   second until it has it, then every `heartbeat_interval`). Only then does the host run A13's head repair and begin or resume
   the run, and report `ready`.
4. The row becomes `routing`; the route loop applies the snapshot; the two probes (4.2) pass; row `ready`; `game_links`
   answers.

A failure runs the 2.4 disposition and leaves the session in its open phase with its reservation, retryable.

### 2.2 What "ready" means

`GET /control/status` returns `StatusReport {placement_id, generation, session, campaign, revision, assets_digest,
catalog_digest, invocation_id, engine, run, fault: Option<StartExit>, start_phase, links_generation, members_revision,
room_code}`, with `run: AwaitingClaim|Lobby{open}|Preparing|Active{paused_causes}|Ended{session, run_generation,
kind: End|StartAborted|Abandoned, cause}`. The portal accepts `ready` only when the ids equal what it placed, `revision`
and the digests equal `release.json`, the engine is started and `run` matches the descriptor's `session_phase`
(`AwaitingClaim` never). `fault` carries a post-listener typed failure. Production boot is runner S5, its allowlist F6.

### 2.3 The descriptor

`StartDescriptor` (**proposed**, `df_campaign::table_link::descriptor`, JSON in a stdin frame of at most 64 KiB,
`deny_unknown_fields`, `Debug` that prints field names only), **declared by T0**: `placement_id`, `generation`, `placer_epoch`,
`session`, `campaign`, `tenant`, `session_phase` (`lobby|preparing|active|ended`, the portal's view); `adventure` (catalog id
and pinned `content_revision`); `grant` (`none|granted|activated|aborted`, id); `head_session` (`{session, phase, cause}`
of an earlier session whose head the portal ended); `host_member`, `max_seats` (#1849); `public_origin` (this table's origin);
`link_key`, `link_generation`, `join_epoch`, `control_key`, `edge_token`, `callback_token`; `members`, `credit`, `safety`
(`{revision, lines, veils}`, A5); `providers` (`ProviderSelection` and `keys`, at most 8 KiB); `limits`, `trace_parent`.
Arguments (not secret): `--players --bind --control --playground --campaign --catalog --packs --package --kinds --telemetry
--expect-placement`; the frame's `placement_id` and `generation` must equal `--expect-placement`. Nothing secret reaches argv,
the environment, a file or a log.

### 2.4 Typed failures, and what each frees

`PlacementCause` (closed): `CapacityFull`, `Cancelled`, `ProgramMissing`, `NotProduction`, `SpawnFailed`, `SeedFailed`,
`DescriptorRejected`, `ProviderKeyMissing`, `NoEngine`, `NoAdventure`, `PackInvalid`, `StoreFault`, `FenceLost`,
`StoreLocked`, `BindFailed`, `StoreUnavailable`, `StartDeadline`, `ExitedEarly`, `RouteUnconfirmed`, `QueryFailed`, `Unknown`.
Host exit codes (`StartExit`): 64 `DescriptorRejected`, 65 `ProviderKeyMissing`, 66 `NoEngine`, 67 `StoreLocked`, 68
`BindFailed`, 69 `StoreFault`, 70 `FenceLost`, 71 `NoAdventure`, 72 `PackInvalid`, 73 `StoreUnavailable`; read from the
supervisor's `exit` (and `fault` once the listener exists).

| Cause | Frees | Release | Page |
| --- | --- | --- | --- |
| refused **before** the loop issues `Apply` (`CapacityFull`, `Cancelled`, `ProgramMissing`, `NotProduction`) | slot at once | `table_confirm_released` | retryable |
| anything after `Apply` (`SpawnFailed`, `SeedFailed`, `DescriptorRejected`, `ProviderKeyMissing`, `NoEngine`, `StoreLocked`, `BindFailed`, `StoreUnavailable`, `StartDeadline`, `ExitedEarly`, `RouteUnconfirmed`) | slot only on observed `gone` | unclean | retryable with the reason |
| `NoAdventure`, `PackInvalid` | on `gone` | unclean | `can_retry=false` until the release changes |
| `StoreFault`, `FenceLost` | on `gone` | unclean (reconstruction at the next claim) | `restart_table` |
| `QueryFailed`, `Unknown` | held until `Observe` shows `gone` | stays; alert | `Failed` after `placement_wait_limit` |

`SeedFailed` is **post-`Apply`** (seeding is a supervisor step). Drained paths release clean (`table_release_clean`, with
the derived placement token); `table_confirm_released(cause)` calls `release_owner(.., cleanly=false,
may_release_placing=true)`.

### 2.5 The durable record

New migration, schema `df_runtime`, definer functions granted to `df_table_placer` only.

- `table_host_placements (placement_id PK -> placements, tenant_id, campaign_id, session_id, account_id, worker_id, slot,
  port, control_port, generation, placer_epoch, **revision**, desired_process, desired_seq, state CHECK IN ('placing',
  'routing','ready','draining','releasing','released'), intent CHECK IN ('none','idle','restart','end','abandon','cancel'),
  intent_id, restart_pending, root_id, invocation_id, requested_at, ready_at, released_at, release_cause,
  claimed_recovery_epoch, claimed_claim_seq, last_heartbeat_at, last_observed_at, restarts_in_window)`; unique partial
  indexes `(worker_id, slot)`, `(campaign_id)`, `(account_id)` each `WHERE state <> 'released'`.
- Per session (so a sleeping or never-ready session has them): `table_session_presence (session_id, last_phone_seen_at,
  opened_at)` (coalesced to a minute); `table_session_links (session_id, link_generation, join_epoch, applied_generation,
  applied_join_epoch, root_id)`; `table_session_funding (session_id, state)`; `table_funding_commands`; `table_operations`;
  `table_placement_queue`; `table_campaigns`; `table_cutover`; `table_placer_lease`.
- `table_start_decisions (session_id, bound_placement, prepared_digest, attempt, outbox_id, grant_id, roster, party_digest,
  state CHECK IN ('granting','granted','activated','aborted'))`: identity is `grant_id`; a replay is the same `(session,
  outbox_id)` and gets the stored result; a new outbox id after an abort opens `attempt + 1`.
- `table_placement_callbacks (session_id, outbox_id, request_digest, kind, result)`: the durable terminal result of each
  lifecycle call; **the same id with a different digest is refused**. Pruning uses a **per-session contiguous
  `acked_seq` for lifecycle entries only** (dispatch results are keyed `(effect_id, attempt)`, unordered and pruned by their
  settlement); the cap (1,000 per session) **never blocks `activated`, `ended` or `start_aborted`**, which are always
  accepted.
- Functions: `table_queue_enter`, `table_place`, `table_takeover`, `table_claim`, `table_renew`, `table_begin_intent`,
  `table_record_ended`, `table_confirm_released`, `table_release_clean`, `table_start`, `table_session_activate`,
  `table_abort_start`, `table_session_end`, `table_cancel_lobby`, `table_new_links`, `table_worker_register`,
  `table_reconstruction_deadline`.
- **Party freeze (owner Q-E)**: `table_start` replaces the all-members equality: every **present** account-bound seat must be
  an active, authorized seated member; absent signed-in members neither block nor join; guests are guest seats; `blockers_of`
  takes `PartySource::Present`. `table_session_activate(session, grant_id)` checks the owner fence and that the decision is
  `granted`, sets `phase = 'active'` and `activated` in one transaction. `table_abort_start(grant_id)` is a compare-and-set
  (only while `granting` or `granted`): `preparing -> lobby`, unfreeze, append a revert command. **A member or host change
  while a decision is `granting|granted` makes the loop abort it** and the host re-requests.
- **Funding is an ordered per-session command list.** Commerce provides four idempotent operations keyed `(session, seq)`
  (a **named dependency**): `open_lobby_reservation`, `open_run_funding` (absorbs the reservation), `revert_run_funding` (no
  close marker, because `host_funding::open` refuses a closed session) and `close_session_funding`. A command is inserted in
  the same transaction as the change that needs it; **only the lowest unapplied command is sent** (a follow-up such as a
  revert or close appends after it, so an abort during `granting` queues behind the pending open); commerce applies a `seq`
  above the last applied and repeats the same result for a repeat. Each command records its **terminal transition on
  refusal**: `open_lobby_reservation` refused -> the queue entry is cancelled `NotFunded`; `open_run_funding` refused ->
  `table_abort_start` and `start_refused{NotFunded}` (the page leaves `Preparing`); `revert` and `close` are **never refused
  definitively**: retried with backoff and alerted. `table_start` and promotion are refused `FundingBusy` while the session
  has an unapplied command. A reservation has a `lobby_reservation_ttl` (24 h) renewed by presence and by any `ready`;
  entry re-issues an expired one for a `lobby` session; queue expiry or cancellation leaves a live reservation until the
  session ends or its ttl lapses (then the next entry re-opens it); wake needs funding only for a `lobby` or `preparing`
  session whose state is not open. The sweeper finds `phase = 'ended' AND funding <> 'closed'`, `intent = 'end' AND phase <>
  'ended'` and any unapplied command. D0 tests, on a real finance schema: crash between the phase write and funding, a lost
  finance reply, a refused open, an aborted Start that starts again, an abort behind a pending open, a delayed open after a
  close.

### 2.6 Stage 1

| Step | Notes |
| --- | --- |
| `prepare` and its typed failures (`no_adventure`, `pack_invalid`, `hero_not_ready`, `opening_not_ready`, `provider_unavailable`, `store_unavailable`, `prepared_stale`, `authority_changed`) | host; `prepare_failed{reason}` reaches the page |
| `start_requested{prepared, party}` | a runner outbox entry; the portal treats it as the table's request |
| `table_start` -> `start_granted{grant_id, roster}` or `start_refused{blockers}` (`FundingBusy`, `TableClosing`, `NotFunded` retryable or typed) | `StartOutcome::Blocked` is no longer dropped |
| Start commit -> `Activation{Starting}` | the run stays `Starting`: nothing delivered, no play action or `Run` claim admitted (A13 step 3) |
| `activated{run_generation, grant_id}` | `table_session_activate`, then the acknowledgement; the runner then commits `Active` |
| the host dies before the acknowledgement | **the loop does not abort**: it keeps the decision and the session `preparing` and re-places; the replacement's head repair decides (`Starting` resends `activated`; `StartPending` commits or sends `start_aborted`; an aborted grant with a `Starting` head is restored and ended `Ended{start_aborted}`, A13 step 5) |

Decisions and receipts are keyed by **session**, and a lifecycle call is applied under the campaign's **current owner fence**,
so a replacement's resent entry is accepted whichever placement first held the grant. A lifecycle entry names its
`session_id`; an entry for an earlier session (a Continue replaying a prior outbox) applies only to that session.

### 2.7 Host to portal calls

Over a **unix socket** `/run/dftables/portal.sock` owned by `dungeonflux` (the portal has no loopback port for hosts): the
host verifies the server with `peer_cred` (uid `dungeonflux`) before it sends its bearer, and the portal checks the bearer
**and** the peer uid equals that slot's user. Routes `/internal/placement/<id>/<call>`; calls: lifecycle outbox entries
(`start_requested`, `prepare_failed`, `activated`, `start_aborted`, `ended`, `dispatch_result`, `usage`), `dispatch_claim`,
`dispatch_inspect`, `heartbeat`. The heartbeat (1 s until the fence arrives, then 15 s) carries `{generation, hb_seq, nonce,
presence, start_phase, acked_seq, applied: {link_generation, join_epoch, members_revision, safety_revision}}`. Its **answer**
(authenticated with `control_key`, echoing the nonce) carries the claimed fence, `lease_until`, the credit signal, the
membership snapshot, the safety profile `{revision, lines, veils}`, `{link_generation, join_epoch, link_key}`, the current
`join_token` the TV pulls for its QR, and a pending drain. **Everything the host must learn travels in the answer**, so no push
needs retry.

### 2.8 Page states (#1832, #1424, #1425)

`GameLaunchView` is the single wire view (**proposed**): it loses `launcher_url` and gains `table: PlacementView`, `start:
StartView`, `display_url` (serialized **only for `can_manage`**), `join_url`, `room_code`; `GameLinks.player_url` becomes
`join_url`. A signed-in player's phone link comes from `GET /app/api/sessions/:id/seat-link` (a signed-in member, the account
host included, gets `join_url` plus a fresh seat grant). `PlacementView`: `NotOpened`, `Queued`, `Starting{stage}`, `Ready`,
`Unresponsive`, `Failed{cause, can_retry}`, `Asleep`, `Stopped{reason}`. `StartView`: `NotRequested`, `Preparing`,
`Refused{reasons}`, `Granted`, `Starting`, `Active`. **One action rule**: `open_table` for `Failed` only when `can_retry` and
for `Asleep`; `restart_table` for `Unresponsive`, `Stopped{Crashed}`, `Failed(StoreFault|FenceLost)`; both only for
`can_manage` callers (a guest acting host sees "ask the host"). Non-managers see the join link when `Ready`. The view is derived
from `last_observed_at` and `last_heartbeat_at`, so a crash shows within `health_interval` plus one page poll (<= 5 s);
`Unresponsive` is a running unit with no heartbeat for `3 * heartbeat_interval`.

## 3. Session links

### 3.1 Credentials

| Credential | Held by | Proves | Life |
| --- | --- | --- | --- |
| display boot token (role `display_boot`) in `/tv?k=` | the TV | the portal handed a manager this link; only at `GET /tv` | 5 min; redeemable again until its credential makes its first frame request |
| display credential (role `display`) | the TV page | a boot token was redeemed; at frame, media, ack; never a boot token | 12 h sliding: the host re-signs it (it holds the key) in a response header on use |
| join token (`join`) plus room code in `/play?k=&code=` (the QR) | any phone | the portal handed this URL out; admits a **guest**; the code is a second factor, never alone | 2 h, many uses, revoked by `join_epoch` |
| seat grant (`seat`, bound to one member) | a signed-in player's phone, the account host's included | account member `m` | 10 min, single use |
| probe token (`probe`) | the portal | the edge, route and host check work | 60 s, single use, one per probe |
| seat key | one phone | the seat | until removed or the session ends; per-session seat book in the campaign root |

Owner Q7: a **room code alone admits nobody**; a phone without a camera gets the link from the host's phone. The shell at `/play`
and `/tv` loads for anyone and shows nothing; `PLAY_ROOM` needs a credential. The QR is `public_origin + /play?k=<join
token>&code=<code>`, the join token pulled in the heartbeat answer.

### 3.2 Token and keys (**proposed**, `df_campaign::table_link::token`)

`v1.<role>.<session>.<link_generation>.<epoch>.<expires_s>.<nonce>.<member_or_zero>.<mac>`, `mac = HMAC-SHA-256(link_key,
all preceding fields)`, constant time. **The role is a signed field.** `link_key = HKDF(root, "df-link" || session ||
link_generation)`: per session and generation, so a display credential, a seat grant and every seat key **survive a wake or
re-placement**. `epoch` is `join_epoch` for role `join` and `0` otherwise, so **rotating the guest invite never touches the
TV or seated phones**. Symmetric, so a compromised host could mint tokens for its own session (accepted). A token is refused on
a wrong session, generation, role, expiry, stale `join_epoch` or spent nonce. Spent nonces and display issuance
(`boot_nonce -> device id`, `first_used`, the revoked-device set) are **persisted write-ahead in the campaign root**, bounded;
a full store refuses new single-use redemptions with `try_again`. Redeeming a boot token again before `first_used` issues a
new device id and revokes the unused one; the first frame request carrying a credential spends the boot token. Tests: a lost
bootstrap reply, two concurrent redemptions, a crash after the replacement and after the first frame, a boot token at frame,
media and ack.

### 3.3 Binding, redemption, revocation (#1261, #1282)

- **Membership snapshot** `{revision, [member]}` (descriptor, then every heartbeat answer); a seat grant is honoured if its
  member is in it, so a signed-in player can join session zero before Start. The host applies a snapshot at least as new as
  the held one and drops every bound seat whose member is absent; it reaches the runner as `POST /control/revoke
  {revision, members}`: parked operations end `Superseded{Revoked}`, private output is withheld, a `StepCommit` carries the
  seat's `membership_revision`, long polls get 401 and media links die. A write that **passed its fence check before the
  revocation stands**; it is **not delivered to that seat** (not "not committed", runner F1). The revoked set is persisted.
- **Redemption**: the phone page reads `k`, `code` and any grant from `location`, strips them (`history.replaceState`) and
  sends them in the body of `PLAY_JOIN`. A seat grant is consumed on the first successful bind of `member <-> seat-key hash`;
  the same grant and key again is idempotent; the same grant from another key is refused.
- **Member lease (owner Q-B, A7 "Portal silence")**: with no valid portal answer for **120 s** signed-in seats are paused
  (actions refused `membership_unconfirmed`, parked work held at commit, private output and media withheld) until a **fresh**
  answer (matching the outstanding request's nonce, `issued_at` inside `claim_retry_window`; an equal revision is accepted, a
  replay is not). Guests and the TV are unaffected.
- **Portal-side cutoffs**: a seat grant is issued only to a currently active member; a member or host change while a Start
  decision is `granting|granted` aborts it (2.5); safety and membership changes reach the host in the next answer (the
  host applies them under A5 and the fence above), so the portal's boundary is the answer, not a push.
- **Two operations**: "New join link" bumps `join_epoch` only; **"Reset all access"** (`table_new_links`) bumps
  `link_generation`; both ride the heartbeat answer, the host acknowledges in its next heartbeat (`applied`), the page shows
  the change pending until `applied_*` match, and a sleeping session gets them in its next descriptor. Old-generation
  everything, **seat keys included**, stops verifying. Seat keys are per session and generation.
- **Media** links are self-authenticating (the audio player cannot send a header): the signature covers `{file, expiry,
  credential id, credential epoch}` and the route checks the credential is still valid and A6's `MediaGrant` covers it.
- **End**: the host writes `credentials_closed` into the checkpoint before `ended`, so no credential of that run verifies
  after a restart. Responses on frame, seat, media, bootstrap and `PLAY_ROOM` are `Cache-Control: private, no-store`.
- **TV recovery**: the display credential is in `localStorage` **on that table's own origin**; a reload, wake or restart
  needs no portal.

### 3.4 Authorization by route (slice H3)

| Route | Credential |
| --- | --- |
| `PLAY`, `/tv`, `THEME`, `DICE`, `PACKAGE`, `CAPABILITIES` | none (shell) |
| `PLAY_ROOM`, `PLAY_HELLO` | join token, seat grant or seat key |
| `PLAY_JOIN`, `PLAY_JOIN_CODE` | join token **and** code, seat grant or seat key |
| `PLAY_JOIN_STATUS`, `PLAY_HEROES`, `PLAY_SEAT_*`, `PLAY_CREATION*`, `PLAY_LOOK*`, `PLAY_SEAT_ROLL`, `PLAY_SEAT_PAGES`, phone `PLAYGROUND_FRAME`, media | seat key (member lease live if bound) |
| `FIXTURE_FILE` | signed link in the caller's frame under a `MediaGrant` |
| `DISPLAY_FRAME`, display media | display credential (or a probe token once) |
| `PLAY_ACK` | display or seat credential |
| everything else (`/canvas.json`, `/playground`, `CONTROLS`, `REVISION`, `FIXTURE_LIST`, `/dev/*`, `/control/*`, `/healthz`) | **not mounted** |

The runner owns `production-routes.json`; H3 adds `/tv` and `DISPLAY_FRAME` (A6's display projection, never `/canvas.json`).
TV bootstrap: `GET /tv?k=<boot token>` -> verify -> **no cookie**: the page carries the display credential in a
`<meta name="df-display">`, stores it, sends `X-DF-Display` and strips `k`. No table response carries `Set-Cookie`. Each refusal
is one audit line `LINK refused role= reason=`.

### 3.5 Control listener and edge identity

`127.0.0.1:<control_port>`: `GET /control/status`, `POST /control/revoke`, `POST /control/drain {intent_id, intent}` (L1).
`Authorization: HMAC <ts>.<nonce>.<mac>` with `mac = HMAC-SHA-256(control_key, method || path || SHA-256(body) || ts ||
nonce)`, 30 s skew, a bounded nonce cache. The edge sets `X-DF-Edge: <edge_token>`, `X-Forwarded-For` (replacing) and
`X-DF-Session`; the host honours the forwarded address only with its own edge token and refuses (421) another session.

### 3.6 Join limits (#1331)

| Class | Limit | Effect |
| --- | --- | --- |
| guesses (invalid token, wrong code, invalid grant) | per address doubling backoff; per session 30 a minute | refuses guesses only; **a valid signed token or grant bypasses the address backoff** |
| valid new admissions | per address 10 a minute; per session `max_pending_admissions` 12 pending and a session-wide rate | never consume the guess budget; beyond: `try_again` |
| duplicate joins | idempotent | consume nothing |
| pre-seat status, seated traffic | per seat key and address | 429 for that key |

**The edge applies no per-address limit** (the host does, after authentication, because nginx cannot tell a valid phone from
a guess and a NAT shares an address): the edge keeps only a **per-table flood ceiling** keyed by the table's host label, high
enough never to bind a legitimate table. H3 owns the details (8.1).

## 4. Routing and HTTPS (nginx is the launch edge, owner Q-C)

### 4.1 One origin per table

Every table is its own origin `https://<session>.<table_domain>` (32 hex as the host label), `table_domain` a **separate
registrable domain** from the portal's (config; a wildcard certificate, an operations prerequisite). The page keeps the host's
own paths `/tv` and `/play`: no prefix, no base rewrite, no per-session storage key. A table page cannot read the portal's
responses or storage, its requests to the portal are cross-site (the portal's host-only `Lax` cookies are not sent), and it
**cannot read another table's `localStorage`**. A subdomain of the portal's domain is not accepted by default (same-site).
Entry URLs `https://<s>.<table_domain>/tv?k=` and `/play?k=&code=`; the microphone prompt is per origin.

### 4.2 Route publication and the edge

The reconcile loop's **route** kind: the portal writes `routes.data` (no nginx syntax) in `/var/lib/dungeonflux-edge/`: a first
line `version <placer_epoch>.<counter> sha256 <digest of the rest>` and lines `<32 hex> <port> <64 hex edge_token>` for rows in
`routing`, `ready` and `releasing`, the **full snapshot of the rows**. The root path-triggered `df-edge-apply` (an executor)
parses it with a **strict grammar** (hex and number fields only), requires the version **greater than the last applied** (a
root-owned value), **generates** `snapshot.conf` itself (the maps plus `map $host $df_snapshot_version { default "<version>";
}`), runs `nginx -t` on that generated file, installs it by atomic rename, reloads, then **polls a local-only
`/__snapshot` location until the live workers report that version** and only then writes `applied.json {version, loaded_at}`.
A crash between any two of these re-runs from the top; a reload that kept the old configuration never reaches
`applied.json`. The portal reads `applied.json` as the **observed** route state; a snapshot is the DB state it was generated
from, so same-epoch counters are ordered by the transaction that wrote them.

```nginx
# http {}  include /var/lib/dungeonflux-edge/snapshot.conf;   (generated: $df_route, $df_port, $df_edge, $df_snapshot_version)
limit_req_zone $df_session zone=df_table:10m rate=200r/s;   limit_req_status 429;
# server {}  server_name ~^(?<df_session>[0-9a-f]{32})\.<table_domain>$;  (wildcard certificate)
location / {
    if ($df_port = "") { return 503; }
    limit_req zone=df_table burst=400 nodelay;
    proxy_pass http://127.0.0.1:$df_port;   proxy_http_version 1.1;
    proxy_set_header Host $host;  proxy_set_header X-Forwarded-For $remote_addr;
    proxy_set_header X-DF-Session $df_session;  proxy_set_header X-DF-Edge $df_edge;
    proxy_set_header Cookie "";  proxy_set_header Authorization "";  proxy_hide_header Set-Cookie;
    proxy_ignore_headers X-Accel-Redirect X-Accel-Expires X-Accel-Limit-Rate X-Accel-Buffering X-Accel-Charset Set-Cookie;
    proxy_set_header Upgrade $http_upgrade;  proxy_set_header Connection $connection_upgrade;
    proxy_buffering off;  proxy_request_buffering off;  proxy_read_timeout 3600s;
    error_log /var/log/nginx/dungeonflux.error.log crit;   error_page 502 503 504 =503 @session_waiting;
}
```

The table `server` holds only table locations (no `/app`, no `/internal`). At this level repeat the other locations' header set
plus `Permissions-Policy "microphone=(self)"`, `Cross-Origin-Opener-Policy same-origin`, `Referrer-Policy no-referrer` and
`Content-Security-Policy "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline';
connect-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; frame-ancestors 'none'"`. Access logs record `$uri` only.
**The shipped page must satisfy that CSP**: it boots through an inline module, so H2 moves the boot into an external
`/playground/boot.js`. **Asset resolution**: the host reads `release.json` at start (entries `{id, path, sha256}`), serves
`/playground/boot.js` and `/playground/pkg/*` from the entries `boot` and `pkg`, and exits `PackInvalid` on a digest
mismatch. A woken session has a new `edge_token`; the host refuses another token.

**Readiness probes (HTTP only)**: once `applied.json` shows the row's version, the portal makes **two probes** through the
real edge listener (TLS, the table origin as TLS name and `Host`), each with its own single-use probe token: `GET /play?k=` and
`GET /tv?k=` (the entry routes of both surfaces). The host answers 200 with `X-DF-Placement` and `X-DF-Generation`.
`ready` needs both within `route_confirm_deadline` (30 s). **Probes cannot show a browser boots**: the real-browser boot check
under the production CSP (mount and render `/play` and `/tv`, no CSP violation) is a **release gate** in E1 and S1, not a
per-placement step.

### 4.3 Transport, packaging, cutover

- A frame request waits at most 25 s. Acceptance: a 3-minute run of back-to-back polls through the edge with a change
  injected mid-poll and an `nginx -s reload` in the middle, no reconnect error. No WebSocket (0.5); a test-only echo upstream
  (`edge_upgrade_canary`) proves only that the configuration passes an upgrade.
- **Packaging (E1)**: `/opt/dungeonflux/table/<revision>/{bin/df-table (--no-default-features), assets/playground, pkg, kinds,
  content/adventures.json, packs, release.json}`, the supervisor, `df-edge-apply`, the nginx server and snippets.
- **Cutover (E1)**: `/sessions/`, `/gameplay`, `/pkg/`, `/assets/splat/`, the fixed `/tv` and `/play` rewrites and
  `__GAME_PORT__` are removed and answer 404 on the portal host.

### 4.4 Microphone gate

On each **physical** iOS Safari and Android Chrome phone through the staging HTTPS table origin: grant permission, submit a
recording, observe the **draft on the phone** (the log records duration and character count, never the transcript,
`seat/routes.rs:783-794`), drop the network, reconnect, submit a second recording. Staging is the acceptance origin (owner Q5).

## 5. Credentials, spend, outages

### 5.1 Keys: in memory only (owner Q1)

- **Custody**: the portal unit loads `LoadCredentialEncrypted=` (ciphertext at rest); the plaintext is in a ramfs directory and
  is read once into `ProviderKeys` and the root list (no `Debug`, no `Clone`, zeroized). A key in an `EnvironmentFile` or any
  file under `/etc` or `/var/lib` is refused by config validation. **Fail closed at start (portal and host)**: the credentials
  mount is `ramfs` (or `tmpfs` with `noswap`); no active swap and `MemorySwapMax=0`; **crash collection cannot persist
  plaintext**: `core_pattern` is exactly `|/bin/false` and `coredump.conf` has `Storage=none`, `ProcessSizeMax=0` (`LimitCORE=0`
  alone is not proof). The preview runs with `custody_checks = preview` (the check logic is tested against fixtures, the
  host is loopback-only and logs that checks are relaxed).
- **Delivery**: `providers.keys` in the descriptor, portal -> supervisor socket -> the child's stdin; zeroized after use.
- **Boundaries** (config `TablePlacementSettings`, typed enums validated at boot, into `ProviderSelection`): text (API, **no
  Codex CLI**), voice, speech to text, music, scans (the scan port and fake are **runner S6's**; K2 selects the hosted
  provider behind it), images (`Hosted{fal, model}` over `df-providers::fal_image`, owner Q-D; production refuses `CodexCli`
  and `Forge`). `table_launcher = supervisor{socket} | detached`, `edge = nginx_file{path}`, `credentials_source` are typed
  config too.
- **Typed start failure**: no text key -> exit 65 `ProviderKeyMissing`; other keys absent make that medium unavailable (#1867).
- **Canary gate (K1, S1)**: one canary key appears nowhere in: `argv`, `/proc/<pid>/environ`, logs, audit lines, spans, the
  telemetry store, the supervisor journal, a core file after a **dump-triggering crash** (a deliberate `SIGSEGV` in a test
  build, portal and host, on the target host, then `coredumpctl list` and the dump directories are empty), the credentials
  directory beyond its one file, or any file under `/var/lib/dungeonflux-*` and `/run/dftables`; including an **early exit**.

### 5.2 Paid dispatch: defer to A2 and commerce

The runner's **A2 transition table and attempt records** own each call's state; commerce's **`claim_dispatch` contract**
(`commerce-service.md` spend admission, `service-operations.md`, `df-session/src/effects.rs`) owns the permit, the entitlement,
payer, quote, rights and hierarchical-limit checks and the protected-journal requirement; **neither is restated here**, and
the in-host key exception waives none of it. Placement supplies only: the three routes (`dispatch_claim`, `dispatch_inspect`,
`dispatch_result`) over the socket of 2.7; the `fence` the host presents (checked against the placement's current owner
fence and a live lease before commerce is called); the **scope gate** (`Lobby` claims draw on the lobby reservation, `Run`
claims wait for `Activation{Active}`); and the credit signal in the heartbeat answer. Money reconstruction after an unclean
owner uses the existing `reconstructing`/`frozen` states and `table_reconstruction_deadline` (a wrapper over
`record_reconstruction_deadline`): paid work is refused until reconciled, play continues on what needs no paid call. **Residual
risk of owner Q1**: the service cannot stop a send it did not permit.

### 5.3 Outages (#1838, #1867, no invented answer)

| Cause | Decided by | The table sees | Progress |
| --- | --- | --- | --- |
| text key missing | placer | `Failed(ProviderKeyMissing)` | start refused, lobby open |
| text provider unavailable (total) | runner A2/A3 | every judged line **offered back**; free actions and rolls keep working (Bag, map taps, rolls, X-card, pause, Leave); a narration failure after its decision committed does not undo the outcome | the ask stays open, nothing answered for the player |
| image, voice, music, scan unavailable | host broker | the small notice, last picture stays | play continues on text |
| credit spent | owner policy | auto-pause, host top-up | paused by rule |
| `reconstructing`/`frozen` | finance | the same notices | text lines offered back |
| portal unreachable | host | claims fail after `claim_retry_window` (20 s) | seats play; signed-in seats pause at 120 s |

## 6. Lifecycle

### 6.1 Timers (owner-settled)

Host: TV closed 30 s, every phone away 5 min, host replaced 3 min, a player leaves after Leave or 10 min. Placement (owner Q4):
**release after every phone has been away 15 minutes**, **abandon after 12 hours**, **saved state kept for the campaign's life**.
Both clocks read `table_session_presence.last_phone_seen_at` (and start at `opened_at` for a table never ready),
independently of the `AllAway` latch. An idle placed table **charges nothing** (1.4).

### 6.2 Idle, wake, restart

- **Idle** applies to a placed table in any open phase (a session-zero lobby included; session, funding and reservation
  untouched; the page shows `Asleep`). No release before `wake_grace` (5 min) after `ready`; a wake resets the clock. At 15 minutes
  the loop sets `intent=idle` and the drain (`{intent_id, intent: idle}`) rides the heartbeat answer; the host may refuse by
  presence (`drain_refused`). **The portal does not force-stop a responsive table**: with no `ended` within `drain_deadline`
  (60 s) it clears the intent and tries at the next sweep; **an unresponsive table** (the unit running, no heartbeat for
  `unhealthy_after` and an operator alert) is force-stopped like any crash (6.4). **A clean exit after a committed
  `ended{outcome: idle}` is `asleep` whatever the intent now reads**; a higher-priority intent set meanwhile then applies.
- **Wake** is `open_table` by a `can_manage` account caller. It places a new generation on the same root for the session's real
  open phase (a lobby reopens; `preparing` repairs from its head; `active` boots through A13's `Active` path paused with the
  runner's causes). TV and phones keep their credentials (3.2).
- **Restart** (`restart_table`): `restart_pending` is set on the row (durable); the loop drains, **force-stops if no `ended`
  within `drain_deadline`**, and on observed `gone` with `restart_pending` places the next generation, so a portal crash
  never turns a restart into an asleep table. A force-stop never commits an End.

### 6.3 Abandon and End

- **Abandon applies only to a released table** (asleep or never ready): `now - max(last_phone_seen_at, opened_at) >=
  abandon_after` runs `table_session_end(abandoned)` (or `table_cancel_lobby` for a `lobby` session); the next boot gets
  `head_session` and the runner commits `Ended{abandoned}` (A13). The session's first recorded cause wins; a later `Ended{End}`
  report on an ended session is ignored.
- **End** is the host's: it commits `Activation{Ended{cause}}` then sends `ended{outcome: end}`. **The portal applies an End
  only when it learns the head is `Ended` with `kind: End`** (the callback, or a booted host's `StatusReport.run =
  Ended{kind: End}`); `kind: StartAborted` is handled as an abort (2.6), never as End. Then, idempotently: `table_record_ended`,
  `table_session_end` (phase `ended`), the funding close command, acknowledge, stop, `gone`, clean release. A host that dies
  after committing End is **re-placed by the loop** (2.0), boots `Ended`, reports it and the End is applied, with no manager step.

### 6.4 Crashes, takeover, expiry

All of this is the loop of 2.0: the supervisor's observed state replaces any special "adopt"; a different process or
generation on the slot is `Unknown` and held with an operator alert; a failed probe on a running unit releases nothing; an
observed `gone` with desired `run` is re-placed (budgeted); a `preparing` row is never aborted by the loop on a gone host,
the replacement's head decides (2.6).

### 6.5 Intents, durably

`intent` is a durable CAS with priority `end` > `cancel` > `abandon` > `restart` > `idle`. The drain carries its kind and the
host's `ended{intent_id, outcome}` says what it **committed**; the portal acts on the outcome.

| Intent | Host outcome | Before the acknowledgement | Session, funding | Release |
| --- | --- | --- | --- | --- |
| `idle` | `idle`, stays `Active` | `table_record_ended` | unchanged | clean |
| `restart` | `restart`, stays `Active` | `table_record_ended` | unchanged | clean, or unclean if forced; then place |
| `end` (host) | `end` | `table_record_ended`, `table_session_end`, close command | ended, closed | clean |
| `cancel` (lobby only) | `cancel` | `table_cancel_lobby` | ended, closed | clean |
| `abandon` | none (released table) | portal alone | ended, closed | n/a |

Under the session row lock `cancel` is refused (`StartInProgress`) while a decision is `granting|granted|activated`, and
`table_start` is refused (`TableClosing`) while `intent=cancel`. Wake while an intent is open is refused until `released`.

## 7. Local development parity

`account_app_preview` gains `DF_PREVIEW_TABLE_HOST=<production df-table>` and `DF_PREVIEW_PUBLIC_ORIGIN`: the real placer
loop, descriptor over stdin, tokens, callbacks, `table_host_placements` in a **real PostgreSQL**, real commerce permits and
the production binary run behind a **real local nginx** with a locally trusted wildcard certificate for a local `table_domain`
(the script makes it). `DetachedLauncher` runs the host as a detached process (not kill-on-drop) with an `INVOCATION_ID` it
records, speaking the same `Apply/Observe` semantics, so restart, takeover and expiry behave as in production; it is
**not** evidence for systemd, uid or file isolation, supervisor crash recovery or the custody checks (`custody_checks =
preview`); S1 proves those on staging. A stand-in proxy is not accepted. For a LAN phone a development tunnel is allowed if its
HTTPS name answers `/healthz-edge` from the local nginx and supports the wildcard name; otherwise staging is used. D1 removes
`fakes/campaigns_runtime.rs`, `FakeCampaigns::use_runtime`, `DF_PREVIEW_RUNTIME_ORIGIN`, `DF_RUNTIME_LAUNCH_SECRET`,
`DF_GAME_LAUNCHER_URL`, `launcher_url`, `game_launcher_url`.

`development/run-hosted-preview.sh` (D1, run by the coordinator, **phones driving play**): Play now -> open the table -> TV link
-> QR -> a guest joins -> one hero not ready -> Start refused by `prepare` -> fix -> granted and activated -> one real turn (a
line judged, a roll, narration, a plate) -> kill and restart only the portal and find the table -> a portal outage past 120 s ->
all phones away: the table sleeps (a shortened `idle_release_after`) -> wake, TV and phones reconnect without new links -> End ->
`ended`, process gone, route removed.

## 8. Slices

One bounded task per worker; a slice's test uses only what is before it in the order below.

| # | Slice | Files | Entry-point acceptance | Customer sees |
| --- | --- | --- | --- | --- |
| P0 | Page states over a fake | `df-account-app/src/wire_campaign.rs`, `view/campaign/play.rs`, `df-portal/src/app_api/{campaign,ports}.rs`, `fakes/campaigns*.rs` | `Ready` shows "Open on your TV" and the join QR; no launcher wording; stages and slow text; the one action rule (2.8); `Refused{reasons}`; `Stopped` within one poll | the page over a fake (#1832 UI) |
| T0 | Shared contracts | `df-campaign/src/table_link/{token,descriptor,callback,status}.rs` | token round trip on a controlled clock, every refusal, `deny_unknown_fields`, no `Debug` of secrets, `StartExit`, control HMAC, derived-secret independence | nothing |
| R0 | Platform spike on staging | `deploy/demo/` supervisor service, provisioning, `df-edge-apply` | the 1.2 R0 list; edge apply refuses a lower version, loads the checked bytes and writes `applied.json` only after the live generation reports it; **freezes the supervisor and applier protocols** | nothing |
| H1 | Host production start | `df-table-host/src/{options,serve,player,main}.rs`, `control.rs`, `descriptor.rs` | frame on stdin, `--bind`, `--control`, `--expect-placement`, exit codes 64-73, `production` marker, `/control/status` only, the custody start check, a canary absent from a **started** host (against a callback fake); `ready` waits on runner S5 | nothing |
| H2 | Host credentials and boot module | `df-table-host/src/{text,locate/scan,speech/limits,music/backend,guard,media_links,seat/room}.rs`, `assets/playground/index.html` -> `boot.js`, `df-playground/src/app/seat.rs` | no env key read in production; Host header = `public_origin`; external boot module; assets served only on a `release.json` digest match | nothing |
| R1 | Placer and launchers | `df-runner/src/{placer,slots,table_host,supervisor,detached}.rs` | the loop against a stand-in host and an in-memory directory: every 2.4 cause, a stale epoch refused, a supervisor crash at each step, an early exit surviving a supervisor restart, takeover re-stamping, a canary trace | nothing |
| D0 | Directory migration and role | new migration, `df-persistence`, `df-hosted/src/table_placement.rs` | real PostgreSQL: exclusion and cutover tests (1.4), idle meter fixture, the funding command list incl. refusals and aborts (2.5), decisions and replay, indexes, queue and `table_operations`, party freeze, `table_takeover`, an idempotent claim after a committed claim, an expired lease re-placing | nothing yet |
| K1 | Keys and the claim path | `df-hosted/src/config/keys.rs`, `dispatch_*` routes, host claim client | the canary gate (5.1) **against a callback fake**; a missing text key is typed; the A2 table through the three routes (a lost claim reply and inspect, `Cancelled` then `attempt + 1`); reconstruction refusal; credit transitions after S12; **`Lobby` claims wait for the commerce lobby reservation** | a session starts on our keys |
| H3 | Display surface, links, revocation | `df-table-host/src/display.rs`, `playground.rs`, `seat/*`, `media_links.rs`, `guard.rs`, `df-playground/src/role.rs`, `production-routes.json` rows | 3.2-3.6 tests; the ack proof needs runner S2; **the media-grant proof (runner S7) is deferred to L1** | the TV opens only from the portal link; a removed member loses access |
| A1 | Portal adapter, two-stage Start | `df-hosted/src/{table_placement,campaigns,runtime,config}.rs`, internal routes and socket, `open_table`, `df-portal/src/app_api/{router,campaign}.rs` | **cutover**: the old `POST /app/api/sessions/{id}/lobby/start` becomes `open_table` and `play_now` no longer calls `start_session`; neither can start the run or change the party or **run** funding (the lobby reservation is expected at stage 0); a journey with direct loopback to the host: open, links, `prepare_failed`, refusal, grant, `activated`, a lost grant replayed, an absent member not blocking, a portal kill and restart finding the host; links through a `RouteConfirmer` loopback implementation **production refuses** | Play now places a real table; Start works |
| E1 | Edge, packaging, cutover | `deploy/demo/nginx/*`, `deploy/demo/*`, `df-edge-apply`, snapshot writer | `nginx -t`; positive authenticated and negative method/path matrices on the **deployed** nginx and the packaged host (media-grant routes excepted until L1); the real-browser boot check under the production CSP; header and cookie handling; both probes through TLS; the 3-minute poll across a reload; two tables with no shared storage; `edge_upgrade_canary`; legacy locations 404; the live-generation acknowledgement | links work on `https://<s>.<table_domain>` (#1837) |
| L1 | Lifecycle | `df-runner/src/placer.rs`, `df-hosted` sweeper, host heartbeat and drain | 6.1-6.5 on a controlled clock: idle and its refusal, wake, restart across a portal crash, abandon of a never-ready lobby, End by callback **and** by a booted `Ended` head, `kind: StartAborted` not ending a session, the intent table; mounts `/control/drain`; H3's media-grant proof | an empty table sleeps and wakes; ended games stop |
| K2 | Hosted providers | `df-table-host/src/imagegen/{backend,request}.rs`, `df-hosted/src/config` | `Hosted{fal}` by typed config; a fake provider round trip through the placed release; scans through runner S6's port (waits for S6); production refuses `CodexCli` and `Forge` | pictures without local Codex or Forge |
| S1 | Staging acceptance | evidence only | supervisor, uid and file isolation, the custody checks with a real dump-triggering crash, real iOS Safari and Android Chrome microphone, a **phone-only run on the placed release**: a pure deed applied silently (zero `Player` voicings; narration is voiced by default), a closed-schema Jev result validated against allowed ids, a mixed line's exact spoken span, a controlled-clock pass-over leaving the ask open, an outage run (text provider down: lines offered back, free actions play, no double spend; a media outage too), **measured, audible TV playout on a real TV browser**, a fresh-profile TV start and reconnect; after K2 | the launch path on real phones |
| D1 | Local parity | `df-portal/examples/account_app_preview.rs`, `development/run-hosted-preview.sh`, `DetachedLauncher` | the script of section 7 on one machine with real nginx; the old preview path deleted | the coordinator plays the real path locally |

**Order = `in-host-runner.md` A18**: (1) runner F0-F6; P0, T0, R0. (2) Runner S1-S4. (3) Runner S5 over T0's contracts with a
callback fake; then H1, H2, R1, D0; K1; H3 (with S3, S4); A1; E1. (4) Runner S6-S12; L1, K2, D1. (5) Runner S13; S1. (6) Runner
S14-S17. **T0 declares** the descriptor, callbacks, control HMAC and `StartExit`; runner S5 consumes them; delivery is stdin.

### 8.1 Must resolve in the slice design note

- **H3, guest admission under pressure**: the session-wide valid-admission rate across addresses; what authorizes a pending
  guest's polls before approval; recovering a lost first join reply without a second approval slot; a valid new join and a
  pending reconnect during a flood.
- **D0 and L1, queue and idle customer state**: queue-position rendering; the controlled-clock fixtures for the idle and
  abandon races.
- **H2 or runner S2, TV audio**: the unlock and recovery path for browsers refusing playback without a gesture
  (`df-playground/src/audio.rs:4-7,213-246`), a fresh-profile TV start with an audible first scene, heard in S1.
- **R1, H1, S1, telemetry**: the spool contract below (permissions, checkpoint, quota, fault injection).

## 9. Interfaces to freeze (slice that freezes each)

Each slice gives its items rustdoc and a crate-owned entry in `planning/built-interfaces.md` in the same change.

| Contract | Slice |
| --- | --- |
| Supervisor socket protocol (`Epoch`, `Apply`, `Observe`, `Forget`, `Erase`), its state file and `StartSecrets`; the edge data file, `df-edge-apply`, `applied.json`, `/__snapshot` | **R0** |
| `df_campaign::table_link::{token, descriptor, callback, status}`, `StartExit`, the control HMAC, the heartbeat answer, the field list of 2.3 | T0 |
| `TableLauncher`, `TableHostSpec`, `TableLaunchError`/`Cause`, `UnitState`, `PlacementError`/`PlacementCause`, `Placer`, `SlotTable`, `EdgeRoutes` (`FileEdgeRoutes`, `RecordingEdgeRoutes`), `RouteConfirmer`, `SupervisorLauncher`, `DetachedLauncher` | R1 |
| SQL of 2.5 and 1.4 (tables, functions, role `df_table_placer`; migrations 0084 and 0086) and the typed client `df_hosted::table_placement` | D0 |
| `PartySource::Present`, `StartOutcome` returned, `df-hosted admin table-cutover` (calls `df_runtime.table_cutover_record`), the commerce operations of 2.5 | **moved from D0 to A1 (the first two, and the CLI verb) and to commerce (the operations), 2026-11-30, D0 round 2**: D0 delivers the SQL party rule (`table_start`, `table_session_activate`, `table_check_party`), which is the authority; A1 feeds `lobby.rs` blockers the same present list |
| `GameLaunchView`, `PlacementView`, `StartView`, `StartReasonKey`, `GameLinks.join_url`, `CampaignPort::open_table`, `restart_table`, `reset_access`, `new_join_link` and their `/app/api/sessions/:id/{restart,reset-access,new-join-link,seat-link}` routes, `game_links` (changed); **removed**: `launcher_url`, `DF_GAME_LAUNCHER_URL`, `game_launcher_url`, the old Start route as a Start path | P0, A1 |
| Host: `--bind`, `--control`, `--expect-placement`, stdin frame, `production` marker, `/control/{status,revoke}` (`drain` is L1's) | H1 |
| Host: `HostCredentials`, `boot.js`, `release.json` resolution (entries `boot`, `pkg`), the credential-source setting | H2 |
| Host: `/tv`, `DISPLAY_FRAME`, `PageRole::Tv`, `X-DF-Display`, `LINK refused`, snapshot revocation, rows in `production-routes.json` | H3 |
| Portal socket `/run/dftables/portal.sock` and `/internal/placement/<id>/{heartbeat,start_requested,prepare_failed,activated,start_aborted,ended,dispatch_claim,dispatch_inspect,dispatch_result,usage}`, the bearer and peer-credential scheme | A1 (K1 adds dispatch) |
| Config keys: `max_table_hosts`, `table_base_port`, `table_control_base_port`, `table_domain`, `table_launcher`, `edge`, `credentials_source`, `custody_checks`, `placing_lease`, `owner_lease`, `lease_safety_margin`, `member_lease`, `claim_retry_window`, `heartbeat_interval`, `health_interval`, `unhealthy_after`, `restart_budget`, `placement_wait_limit`, `max_waiting_placements`, `drain_deadline`, `ended_ack_deadline`, `wake_grace`, `idle_release_after`, `abandon_after`, `legacy_grace`, `session_zero_cap`, `lobby_reservation_ttl`, `max_pending_admissions`, token lifetimes, `route_confirm_deadline`, `TablePlacementSettings`, `telemetry_spool_quota` | the slice that first reads each |
| `Hosted{provider, model}`, `BackendSwitch::Hosted` | K2 |
| `DF_PREVIEW_TABLE_HOST`, `DF_PREVIEW_PUBLIC_ORIGIN` and the removals of section 7 | D1 |

## 10. Owner decisions applied (settled) and dependencies

From `pre-combat-play.md`, "Hosted placement": keys in memory only (5.1); a native child in its own systemd slice (1.2); 4
hosts and one placed session per account as placeholders (1.3); release after 15 minutes all away, abandon after 12 hours,
state kept for the campaign's life (6.1); staging for real phones and a tunnel for the coordinator (4.4, 7); one live table
per campaign (1.4); guests with the signed join link and seat key, only the host has an account (3.1); an idle table
charges nothing (1.4); the placement owner holds the host-side fence through `df_table_placer` (1.4); 120 s portal silence
pauses signed-in seats only (3.3); nginx behind a swappable snapshot (4.2); fal selected by config (5.1); Start proceeds
when an absent signed-in member never joins (2.5). **Start is a host or acting host control** (#1849).

**Dependencies** (named, not decided here): `in-host-runner.md` A1, A2, A5, A7, A13, F6, S2-S7, S12 and its S6 scan port;
commerce's lobby reservation, the four operations of 2.5 and `claim_dispatch`; `erasure-retention-policy.md`; #1841.
**Runner changes this design relies on**: `drain_refused`, the `restart` outcome, `dispatch_inspect` returning
`Unclaimed|Claimed{permit}`, `StatusReport.run = Ended{kind}` on boot. **Operations prerequisites**: a wildcard certificate and
DNS for `table_domain`. **Open questions for the owner**: none from this design.

## 11. Observability

- **Correlation**: `trace_parent` carries the portal's W3C context; the placer, supervisor adapter and host emit through
  `df_observe::begin(&OperationContext, method) -> OperationSpan` with typed attributes (`placement_id`, `generation`,
  `session`, `slot`, `invocation_id`, `request_id`, `intent_id`, `outbox_id`) beside `record_audit_line`; the adapter exposes
  `undelivered_audit_lines()` and a span-drop count so loss is visible.
- **Events**: `PLACEMENT queued|placing|applied|running|ready|routing|route_live|links_published|failed cause=|draining|released
  cause=|reattached|lost|epoch`, `START requested|granted|refused|activated|aborted`, `LINK issued|refused|revoked lag_ms=`,
  `FUNDING seq= op= applied|refused`, `SUPERVISOR accepted|step|gone`, `EDGE applied|live`. No event carries a token, code, key
  or descriptor value. Measures: `accepted_to_ready_ms`, `ready_to_route_live_ms`, `route_live_to_links_published_ms`,
  `revocation_lag_ms`; "first link **shown**" is a browser observation.
- **Spool handoff (one rule)**: each placement writes `/var/lib/dungeonflux-telemetry/<placement_id>/`, created by the
  supervisor (owner the slot user, group `dungeonflux`, mode 0750, setgid), records carrying `placement_id`; the portal's
  ingestor reads running and finished directories, and **`Forget{placement_id, ingested_through}` is the durable
  acknowledgement** after which the supervisor deletes the directory; an aggregate `telemetry_spool_quota` makes a full spool
  report an explicit lost range. S1 proves with controlled faults: a stopped exporter keeps capturing, replay after a restart is
  duplicate-free, a lost range is reported, and two placements on one slot never mix.
- **Bounded owned work**: the loop's tasks live in a `JoinSet` owned by the `Placer` and abort on drop; callback receipts
  (1,000 per session, never blocking End), nonce caches (1,024, 60 s; single-use nonces until expiry, fail closed when full),
  the open-request registry, every supervisor and control call has a deadline; persistent revocation and funding rows are
  capped per session and expire.
- **Canaries**: R1 emits one trace from the loop's first request to the stand-in host's `ready`; A1 adds an exporter outage and a
  lost portal; S1 repeats it across the edge and supervisor.

## 12. Review history

Rounds 1-4 built the launcher, the two-stage Start, the edge, derived secrets, the funding API reality, session-keyed
credentials and display purposes. Rounds 5-7 **simplified**: one root supervisor and one origin per table (rounds 5-6); in round
7 the placement row became the only durable owner and **every external step became "request id -> observed result" under one
reconcile loop**, which now covers process acceptance, takeover, nginx generation acknowledgement, refused funding, a
provisional versus committed End and crash recovery. Paid admission and settlement are cited, not restated. Section 8.1 lists
what the slice design notes still resolve.

## 13. Open findings by slice (round 8)

This document is frozen as the working design; each slice resolves its findings in its own design note. Numbers are those of
`artifacts/tmp/prod/i1833-placement-design/judge8-verdict.md`.

1. Blocker, a finished placement restarted by supervisor replay: **R0** (durable terminal result fencing a replayed `run`;
   supervisor loss then unit exit before reattachment, exit cause preserved) and **R1** (portal never re-places on a terminal
   result without the budgeted rule).
2. Blocker, takeover not fencing executors at the handoff: **R0** (executor authority, superseded observations, late
   requests) with **R1** (re-publishing desired state) and **E1** (the edge high-water mark and a single replaceable input file).
3. Blocker, slot UIDs do not establish listener identity: **R0** (supervisor owns the slot's listeners) with **H1** and **E1**
   (authenticating the process behind a port before credentials are sent).
4. Major, route removal and slot reuse out of order, include-directory policy: **E1** and **R1** (one withdrawal transition,
   reuse after acknowledged withdrawal and old workers drained).
5. Major, edge configuration and probes: **E1** (valid `server_name` regex, upstream error interception) and **H3** (what each
   entry probe consumes and what proves the intended placement).
6. Blocker, Stage 0 and Start funding transitions: **D0** (promotion rule versus pending commands, `granting` to `granted`
   transaction, replay while pending, late success after abort) and **A1**.
7. Major, Start revocation cutoff is asynchronous: **D0** (serialize activation with membership change or validate the party in
   the activation transaction) and **H3**.
8. Blocker, End recovery can run out of attempts: **L1** (a durable End obligation that survives the crash budget, capacity and
   boot failures; abandonment must not record `abandoned` over a committed End) with **D0**.
9. Major, one durable drain contract: **L1** (single submission and reply path, late committed outcome by intent id, a
   heartbeating host that never finishes still reaches abandonment) with **H1**.
10. Major, accounting results behind the live play fence: **K1** (an accounting-only acceptance path for a recorded attempt after
    lease loss).
11. Major, legacy cutover and erasure interlock: **D0** (positive legacy exit evidence) and **R1** (serialize `Erase` against
    `Apply` by suppression generation, including after restore).
12. Major, table-wide flood ceiling blocks recovery traffic: **E1** (an edge policy that preserves frame polls and reconnects);
    pending-guest credentials and lost-join replay stay in **H3**.
13. Major, receipt and spool terminal watermark: **A1** (reserved capacity and a no-re-execution rule for pruned ids) and **R1**
    and **S1** (a sealed final sequence and acknowledgement through it after commit, loss ranges recorded).
14. Major, freeze order and the interface inventory: **R0** and **A1** (assign the socket and peer-auth contract before H1 and
    K1), **H1** and **H3** (`/control/revoke` ownership), **D1** (detached peer check), and every slice for its own first-use
    names (`/healthz-edge`, the drain outcome, section 11 events).
15. Major, two production asset verification paths: **H2** (decide whether `release.json` selects the existing verified
    package loader or migrates it; catalog, packs and kinds lookup).
16. Minor, typed failure mapping and detection bound: **P0** (map queue expiry and reservation refusal to page states) and
    **L1** (the detection bound versus the five-second tick).
