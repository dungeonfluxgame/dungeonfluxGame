# D0: the placement directory (migration 0084, `df-hosted::table_placement`)

Slice note for `planning/hosted-placement.md` D0 (1.3, 1.4, 2.0, 2.4, 2.5, 6.1-6.5, 8.1, 13). One migration
(`crates/df-persistence/migrations/0084_table_placement.sql`, registered in the hosted list after 0080 and in the persistence test
ledger) and one typed client (`crates/df-hosted/src/table_placement.rs`, tests in `table_placement_tests.rs`). The directory stores
and decides; it starts no process, writes no route and calls no commerce. A1 (portal adapter) and R1 (placer loop) call it; L1 and
K1 use its clocks and fences. Customer sees nothing yet.

## What was built

All tables are in `df_runtime`, owned by `df_runtime_definer`, row security forced, **granted to no login**. The portal reaches them
only through `table_*` SECURITY DEFINER functions, executable by the NOLOGIN role `df_table_placer` and nobody else (not PUBLIC; the
tests read the catalog). The role holds no `place`, `claim`, `renew`, `release_*` or `request_placement`: the `table_*` functions call
them inside the definer. The portal login joins the role by membership (`deploy/demo/provision-portal-db.sh`, `deploy/db/create-roles.sh`);
the migration never grants a table to the portal (the open finding about 0083's blanket policies is not repeated).

| Table | Holds |
| --- | --- |
| `table_placer_lease` | the one placer holder and its epoch |
| `table_campaigns` | campaigns the hosted placement owns, `erased_generation` |
| `table_cutover` | per machine, evidence that the legacy runner is gone |
| `table_host_placements` | the placement row (2.5) with unique partial indexes on `(worker_id, slot)`, `(campaign_id)`, `(account_id)` where `state <> 'released'` |
| `table_placement_queue`, `table_operations` | the queue (identity order) and the one owner of `OperationId` replay |
| `table_session_presence`, `table_session_links`, `table_session_funding`, `table_session_ends` | per-session clocks, link generation and join epoch, funding state, the first end cause |
| `table_funding_commands` | the ordered per-session command list |
| `table_start_decisions` | one decision per Start attempt, `grant_id` unique, `(session, outbox_id)` unique, one live decision per session (partial unique index) |

Functions (the placer-facing ones): `table_takeover`, `table_placer_renew`, `table_worker_register`, `table_queue_enter`,
`table_queue_cancel`, `table_place`, `table_claim`, `table_renew`, `table_advance`, `table_observe`, `table_set_desired`,
`table_begin_intent`, `table_clear_intent`, `table_record_ended`, `table_release_clean`, `table_confirm_released`, `table_expired`,
`table_replace`, `table_funding_next`, `table_funding_result`, `table_start`, `table_session_activate`, `table_abort_start`,
`table_check_party`, `table_session_end`, `table_cancel_lobby`, `table_new_links`, `table_presence`, `table_idle_due`, `table_sweep`,
`table_view`, `table_operation`, `table_reconstruction_deadline`. `table_cutover_record` is the operator's (granted to `df_control`).
Internal helpers (`table_enter`, `table_release_row`, `table_abort_internal`, `place_table`, ...) are executable by nobody.

## Decisions

1. **One epoch fences every writer (finding 2's DB half, R1 consumes it).** Each state-changing function takes the caller's placer
   epoch and raises `DF010` unless it equals the current `table_placer_lease.epoch`. `table_takeover(holder, lease)` hands the lease to
   another holder only after it lapsed, raises the epoch, and re-stamps every non-released row in the same transaction. The epoch is
   compared for equality (a slow but current placer is not refused; a new holder always raises it).
2. **Exclusion (1.4, finding 11).** `table_queue_enter` marks the campaign in `table_campaigns` under the `campaign_owners` row lock
   and refuses `legacy_owner_live` while a live owner it did not place is within `lease + legacy_grace`; legacy `place` and
   `request_placement` take the same row lock, and `place` is now a wrapper that returns nothing for a hosted campaign (the body is
   `place_table`, called only by `table_place`). **Positive legacy exit evidence:** `table_queue_enter` refuses `cutover_missing`
   until a row exists in `table_cutover`, and `table_place` raises `DF012` for a machine without one. `table_cutover_record(machine,
   evidence)` stores the row only when no campaign has an unexpired legacy owner lease (it returns the count of live ones, so the
   operator command can print them); a crashed owner's expired lease does not block it, `legacy_grace` waits that out. The operator's
   statement that the runner is not installed is the evidence text; the database cannot see a process.
3. **One live table everywhere.** Slot, campaign and host account are the three unique partial indexes; `table_place` also checks the
   campaign and account before promotion, so a busy account waits instead of failing the transaction, and `table_enter` refuses
   `account_busy` at entry. A hosted table is never superseded: the legacy `place` supersede path is closed for hosted campaigns and
   `table_place` refuses while an unreleased row exists. A row is freed only by `table_release_clean` or `table_confirm_released`
   (an observed `gone`), never by lease expiry.
4. **Queue (8.1: position rendering).** The queue is `queue_seq` order; `table_queue_position` is **1-based, 1 is next**, and `0` means
   not queued; this is `PlacementView::Queued { position }` verbatim and `table_view` returns it. Entry takes `pg_advisory_xact_lock`
   (one key for the queue, taken first by every function that touches the queue, which fixes the lock order: queue, campaign, session,
   owner) and refuses `capacity` past `max_waiting`. A second operation for a queued session joins the same entry. A promotion pass
   settles stale entries with a terminal result in `table_operations`: session or campaign closed (`cancelled`), manager no longer
   `can_manage` (`not_manager`, computed in SQL: the active host, or a co-host with delegation bit 2), refused funding (`not_funded`),
   and a wait past `placement_wait_limit` (`capacity`). An entry whose funding command is still pending, or whose account or campaign
   is busy, is skipped, not failed; the first placeable entry after it is promoted (no head-of-line blocking by funding).
5. **Funding admits promotion (2.5, finding 6).** `lobby` needs its reservation applied and unexpired (an expired one is re-issued by
   `table_enter` and by the promotion pass, then the entry waits); `preparing` needs the run funding applied or a `granting` decision
   (the command pending); `active` needs nothing; any pending command makes `table_start` refuse `funding_busy`.
6. **The funding command list.** Commands are appended in the transaction of the change that needs them (queue entry, Start, abort,
   end), numbered gaplessly under the session row lock, capped at 200 per session (`DF011`). Commerce is told only
   `table_funding_next` (the lowest pending). `table_funding_result(seq, applied|refused)` answers `out_of_order` for a higher
   command, `replayed` for the same answer, `conflict` for a different one, `retry` for a refused revert or close (never definitive:
   attempts rise, the command stays), and on a **refusal** of `open_lobby_reservation` ends the queue entry `not_funded` and of
   `open_run_funding` aborts the Start (no revert: nothing was opened). An applied `open_run_funding` flips the decision `granting ->
   granted` **in the same transaction**; a late success after an abort finds the decision aborted and changes only the funding state, then
   the queued revert settles it. `table_sweep` finds sessions with a pending command and appends the missing close to an ended session
   whose funding is not closed.
7. **Start, decisions and replay (finding 6).** `table_start` answers `pending` until the funding command applies (the host repeats the
   same outbox id; the answer is the stored decision), then `granted` with the roster. The same `(session, outbox)` with another digest is
   `prepared_stale`; another outbox while a decision is live is `start_in_progress`; after an abort a new outbox opens `attempt + 1`.
   Wire reasons are `StartReasonKey` keys (`not_funded`, `funding_busy`, `table_closing`, `party_changed`, `authority_changed`,
   `prepared_stale`) plus the directory's `not_lobby` and `start_in_progress`.
8. **Party freeze (owner Q-E, finding 7).** `table_start` takes the **present** member ids; each must be an active seated member with an
   active account and the placement's host must still be the campaign's host; absent signed-in members neither block nor join; only the
   present members' lobby rows are frozen; `hosted.session_start` (when the table exists) records the present accounts as players.
   **Revocation cutoff:** `table_session_activate` locks the roster's account and member rows and re-validates the party in its own
   transaction before writing `active`; a change aborts the Start (`party_changed`) in that same transaction. `table_check_party` is
   the loop's earlier check. Lock order in `table_start`: accounts (id order), campaign, session. Guests are guest seats in the host and
   have no row here. `PartySource::Present` in `df-campaign`'s lobby blockers is not changed by D0 (see Gaps).
9. **Claim idempotency (2.0).** `table_claim` repeats to the stored fence while the owner is `serving` for this placement at the claimed
   pair with an unexpired lease (`replayed = true`); otherwise nothing. It takes the derived placement token as an argument and sets it
   for the transaction because `claim`/`renew` check its digest; the table functions never persist it.
10. **Lease expiry re-places (2.0, finding 8's DB half).** `table_expired` lists unreleased rows whose owner placing or serving lease
    lapsed (or whose owner moved on). The loop stops the unit, observes `gone`, calls `table_confirm_released(.., lease_expired)`,
    then `table_replace`: same queue, same checks, the campaign host as manager, a new generation on the same root and slot.
    `table_replace` returns `budget` after more than `restart_budget` unclean releases of the session in the window (the page then shows
    `Stopped{Crashed}`); `restarts_in_window` is therefore **computed**, not a column. **End obligation:** `table_record_ended(end|cancel)`
    is durable; `table_idle_due` reports it as `end_pending` until the session is ended, and `table_session_end(abandoned)` refuses
    `end_committed` over it, so abandonment can never record over a committed End. A re-placed table applies the End under the new fence.
11. **Idle meter (1.4, owner Q8).** `table_renew` calls `renew(.., p_progressed := false, p_roll := false)`: no segment is opened or
    rolled for a table, and the progress mark does not move. The fixture runs on the full hosted schema with a funding read that would
    pay for another hour, renews twelve times, and asserts the segment count, the progress mark and zero rows in
    `finance.meter_segment_priced`, the meter journal kinds and the session funding meter columns; the legacy metered renewal over the
    same state is the control that rolls. See Gaps for what this does not prove.
12. **Intents (6.5).** `intent` is a compare-and-set by rank `end > cancel > abandon > restart > idle`; the same id is a replay; `cancel`
    is refused (`start_in_progress`) while any Start decision is live and `table_start` is refused (`table_closing`) while `intent` is
    `cancel` or `end`; `table_clear_intent` drops an unacted intent by id. `table_record_ended` stores the host's committed outcome once.
13. **The clocks (8.1: the controlled-clock fixtures).** The directory has no injected clock: every function reads `clock_timestamp()`.
    The fixtures move stored timestamps (`ready_at`, `last_phone_seen_at`, `opened_at`, lease columns, `entered_at`) back by an exact
    interval, then call `table_idle_due(wake_grace, idle_after, abandon_after)`; the thresholds are parameters, so L1 passes the config.
    `idle` is `state = ready`, no intent, `ready_at` older than `wake_grace`, and `max(last_phone_seen_at, ready_at)` older than
    `idle_after` (a wake resets the clock because `ready_at` is new); `abandon` is an open session with no live row, no committed
    End and not queued whose `max(last_phone_seen_at, opened_at)` is older than `abandon_after`; presence writes are coalesced to a
    minute in the database. The race the fixtures pin: idle with a phone seen, idle inside the wake grace, abandon refused over a live
    row and over a committed End, then applied after release.
14. **Typed failures (2.4).** `release_cause` is the closed `PlacementCause` list of `df-campaign-wire` plus `clean`, `lease_expired`,
    `restart_forced`; `table_operations.cause` is the queue/open refusal list (`capacity`, `not_funded`, `cancelled` are `QueueEnd`'s keys;
    `not_manager`, `cutover_missing`, `legacy_owner_live`, `erased`, `account_busy` are the directory's). A test compares every wire key
    with the constraint text, so adding a wire cause without a migration fails.

## Added by D0 (not in the design text)

`table_placer_renew`, `table_clear_intent`, `table_queue_cancel`, `table_set_desired`, `table_observe`, `table_advance`'s edge table,
`table_check_party`, `table_idle_due` kinds (`idle`, `abandon`, `end_pending`), `table_sweep`, `table_view`, `table_operation`,
`table_session_ends`, `table_cutover_record`; the `account_busy`, `cutover_missing`, `legacy_owner_live`, `erased` and `not_manager`
causes; the `lease_expired` and `restart_forced` release causes; error codes `DF010` (stale placer), `DF011` (command list full),
`DF012` (deploy fact missing). The database does not read the old `df_runtime.refetch_requests` or any dispatch table.

## Acceptance map (real PostgreSQL 55911, `table_placement::tests`)

| Criterion | Test |
| --- | --- |
| exclusion and cutover (1.4) | `directory_exclusion_and_cutover_keep_the_legacy_runner_and_the_hosted_placement_apart`, `the_placer_role_holds_only_the_table_functions_and_no_table` |
| idle meter fixture | `an_idle_placed_table_charges_nothing_over_an_idle_hour_on_the_real_finance_schema` |
| funding command list, refusals, aborts | `a_refused_lobby_reservation_ends_the_queue_entry_and_a_lost_reply_repeats_safely`, `start_funding_refusals_aborts_and_late_replies_keep_the_command_order`, `ending_a_session_queues_its_close_behind_pending_funding_and_a_crash_loses_neither` |
| decisions and replay | `a_start_decision_replays_by_outbox_and_the_party_freeze_binds_only_the_present_seats` |
| indexes, queue, `table_operations` | `the_queue_orders_promotes_settles_stale_entries_and_replays_operations`, `every_typed_cause_and_key_the_wire_names_is_one_the_database_accepts` |
| party freeze, `table_takeover` | `a_member_change_cannot_slip_between_the_grant_and_activation`, `a_takeover_restamps_the_rows_and_fences_the_old_placer` |
| idempotent claim after a committed claim | `a_claim_repeats_to_the_stored_fence_and_a_lapsed_lease_leaves_no_fence` |
| expired lease re-placing | `an_expired_lease_is_stopped_released_and_replaced_within_the_restart_budget` |
| intents, ended, idle and abandon clocks | `intents_take_priority_by_compare_and_set_and_a_committed_outcome_is_recorded_once`, `the_idle_and_abandon_clocks_and_a_committed_end_race_on_the_database_clock` |

## Gaps (handed on)

- **A1:** `PartySource::Present` and `StartOutcome::Blocked` in `df-campaign` (`lobby.rs`, `campaigns.rs`) are untouched; the SQL party
  rule is the authority, the Rust blockers must be fed the same present list. `df-hosted admin table-cutover` (the command that calls
  `table_cutover_record`) is A1's. The portal login's membership in `df_table_placer` is made by the provisioning scripts but not
  exercised by a deployed test.
- **Idle meter:** finance's `meter_funded_until` is still the 0016 stub (`TODO(F)`) returning NULL, so no real meter debit path exists
  to be absent; the fixture replaces the read to prove `renew` would roll and `table_renew` does not. When F lands the read, this
  fixture is the regression test.
- **Funding executor:** commerce's four operations are not built; D0 stores, orders and settles their answers. The commands' idempotent
  `(session, seq)` keys are the contract.
- **Not covered:** the supervisor, edge and host steps of the loop (R0, R1, E1); concurrency tests of two placers racing the queue
  (the advisory lock and unique indexes are the mechanism, serialized in the tests); `table_new_links` and `table_reconstruction_deadline`
  have no dedicated test beyond the grant check; no operator read grant on the new tables (a diagnostic view is a follow-up).

## Round 2 (Sol round 1, `artifacts/tmp/prod/D0/code1-verdict.md`; migration 0086)

0084 was committed, so every fix is a **new migration, `0086_table_placement_round2.sql`** (`CREATE OR REPLACE`; four signatures changed
by `DROP` and `CREATE`). It also re-runs the grants as an explicit allowlist (everything the role held is revoked first; the test
compares the exact list) and **stops with `DF012` when `df_table_placer` is missing and the migrator cannot create it**, so a migration
is never recorded with its grants skipped.

| # | Fix | Where |
| --- | --- | --- |
| 1 | `table_check_epoch` locks the lease row `FOR SHARE` until the transaction ends; `table_takeover` (`FOR UPDATE`) waits for every writer that passed the check, so a stale placer cannot commit after a takeover. Test: a takeover blocked by an open writer, a placement by the old epoch beside it, no live row left on the old epoch. | 0086 `table_check_epoch` |
| 2 | Legacy `place` takes the owner row lock before reading the hosted marker; hosted entry writes the marker under the same lock. Test: legacy `place` blocked behind an uncommitted hosted entry returns nothing. | 0086 `place` |
| 3 | `table_session_end` (end, cancel) needs a live placement of **this** session, tenant and campaign, under its fence, whose `ended_outcome` equals the cause (`record_ended` first). New refusal `end_not_committed`. | 0086 `table_session_end` |
| 4 | Cleanup commands (`revert_run_funding`, `close_session_funding`) are never refused by the cap; ordinary commands stop at 192 of 200. Test at the cap: enter fails `CommandListFull`, the session can still be ended and its close is queued. | 0086 `table_append_command` |
| 5 | `table_enter` decides capacity before it appends `open_lobby_reservation`. | 0086 `table_enter` |
| 6 | `table_sweep` re-checks for a close under the session lock. Test: two sweepers, one close. | 0086 `table_sweep` |
| 7 | `table_place` re-resolves the campaign's current host for the account limit and the row. | 0086 `table_place` |
| 8 | A repeated claim and a clean release (`table_release_clean(.., token)`) answer only to the placement token. | 0086 |
| 9 | The client returns the claim and renewal expiry (`lease_until_ms`) and `live(epoch)` returns every live placement in full (`PlacementRecord`: ports, revision, root, fence, desired, intent) so a new placer rebuilds from rows (`table_live`). | 0086, `table_placement.rs` |
| 10 | Abort reasons are a CHECK-closed set in SQL and `AbortReason` in Rust; the replay of an aborted request decodes (`StartRefusal::Aborted`). | 0086, `table_placement.rs` |
| 11 | `table_session_end(abandoned, .., window)` re-reads presence and the queue under the lock (`presence_fresh`, `wake_queued`). | 0086 |
| 12 | See above: role required, explicit allowlist. | 0086 |
| 13 | `TablePlacementDirectory::open` takes `DirectoryTarget`, no library type; the index lists the event `hosted.table_placement_failed` and every public member. | `table_placement.rs`, `built-interfaces.md` |
| 14 | Recorded as an explicit change in `hosted-placement.md` section 9: `PartySource::Present`, `StartOutcome` returned and `df-hosted admin table-cutover` move to A1; commerce's operations to commerce. Not implemented here (they edit `df-campaign` and `main.rs`, owned elsewhere). | `hosted-placement.md` section 9 |
