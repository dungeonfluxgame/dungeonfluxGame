# H1: host production start

Slice note for `planning/hosted-placement.md` (H1 row of section 8; 1.2, 2.2-2.4, 2.7, 3.5, 5.1, 9, 11, 13) and
`in-host-runner.md` A13/S5. Files: `df-table-host/src/{options,serve,player,main}.rs`, `control.rs`, `descriptor.rs`, and one new
module, `custody.rs`, because the custody start check needs a home that is not `serve.rs`. Customer sees nothing.

## What H1 delivers

A `df-table serve --expect-placement <32 hex>:<generation> --bind <ip:port> --control <loopback ip:port> [--custody-checks
enforced|preview] --telemetry DIR ...` start, in this order, each step failing closed with a typed exit:

1. **Custody check** (before any byte of stdin is read): `custody.rs` reads `/proc/swaps`, `core_pattern`, `/proc/self/limits`
   and `coredump.conf` (+ `.d` drop-ins, last assignment wins) into `CustodyFacts` and `check` decides. A fact that cannot be
   read is a refusal. `preview` reads nothing, says `custody=relaxed` in the start line, and the options accept it only with a
   loopback `--bind`.
2. **The frame** (`descriptor.rs`): stdin read to EOF into a wiped buffer, at most 64 KiB, within `FRAME_DEADLINE` (10 s), then T0's
   `StartDescriptor::from_frame` against `--expect-placement`. A pipe the placer never closes is a refusal, not a wait.
3. **Host-only checks**: with `enforced` custody `public_origin` must be `https` (T0 left the scheme policy to H1); an invocation
   id is drawn (32 hex).
4. **Listeners**: `--bind` (the player listener, `player::listen_on`) then `--control` (loopback only). Either failing is exit 68.
5. **Control listener** (`control.rs`): `GET /control/status` only, every request authenticated first with T0's
   `ControlKey::verify_request`.

Production mode reads no key from the environment on this path: the keys exist only inside the `StartDescriptor`'s zeroizing types,
held by the started host and the control state. (The existing text/voice/music/image backends still read the environment when
asked; that is H2's change, listed under gaps.)

`df-table build-profile` prints `production` or `development` (`BUILD_PROFILE`): the marker the placer checks for
`NotProduction`. A development build also refuses a placed start (`PlacedError::DevelopmentBuild`).

## Decisions

1. **One entry point per kind of start.** `run_serve_until` refuses an options value that carries a placement
   (`PlacedEntry`); `run_placed_until(options, frame_reader, announce, interrupt)` reads the frame and calls the same `serve_started`
   body. The body's only changes: the listener binding (`listen_all`), a control task (`start_control`) stopped with the other
   producers, and one `PLACEMENT host_started` line. Nothing about the plain host moved.
2. **Typed errors, one mapping.** `PlacedError` (descriptor.rs) has `exit() -> Option<StartExit>` and `exit_code()`:
   frame and origin refusals 64 (65 for a missing text key), bind 68, and `ServeError::Placed` returns it. The engine/store exits
   66, 67, 69, 70, 73 already match `StartExit`'s codes (`ServeError::exit_code`); 71 and 72 are runner S5's (catalog, packs).
   The frame refusals never carry any part of the frame (T0's `DescriptorError`).
3. **Custody refusal has no `StartExit`.** (Superseded in round 1 below: it is now `StartExit::CustodyRefused`, 74.) T0 froze ten codes and none is "custody". It exits **1**, which `hosted-placement.md`
   2.4 reads as `ExitedEarly` (consumes restart budget; correct, since rebuilding the frame cannot fix the machine), and the
   cause (`swap`, `core_pattern`, `core_limit`, `coredump_storage`, `coredump_process_size`) is in the last stderr line. A distinct
   code is a coordinated T0 change (`StartExit::CustodyRefused`, 74); proposed, not made.
4. **`/control/status` only.** `/control/revoke` is mounted by H3 (it owns the revocation and link state) and `/control/drain` by L1.
   Until then both answer 404 behind a valid MAC and 401 without one, so a caller learns nothing of the routes. The MAC covers the
   method and the whole request target (path and query), not just the path; the body of a GET is ignored.
5. **Not ready until S5, typed.** `Readiness::AwaitingRunner` is the only state: `engine: false`, `run: AwaitingClaim`,
   `start_phase: Idle`, applied `links_generation` and `members_revision` 0, `room_code` none, digests empty (equal to nothing the
   portal holds). `revision` is the verified package's. S5 and H2 add states and bind the digests; the `match`es in
   `Readiness` make that a compile-time checklist. `PlacedStatus::set_fault` carries a post-listener `StartExit`; the first stands.
6. **The control listener reuses the player listener's connection loop** (`player::serve_control`): at most 16 connections
   (`limits::MAXIMUM_CONTROL_CONNECTIONS`), a header deadline, a write-stall deadline, every connection a task of the one owned task,
   the same two-step stop. The control task is aborted and joined with the lobby, clock and files tasks before the telemetry drain.
7. **Telemetry.** Every refusal writes `CONTROL refused cause=<closed word>` and the start writes `PLACEMENT host_started placement=
   generation= session= invocation= custody= readiness=awaiting_runner` through the host's one audit path (and so the shared
   telemetry store). No line carries a token, a key, a code or a descriptor value. `trace_parent` is carried in the descriptor
   but not yet turned into an `OperationSpan`: the host composes no tracer provider (gap).
8. **Dependencies.** `zeroize` (already in `Cargo.lock`, pinned like df-campaign) so the 4 KiB read chunk is wiped; `df-campaign`'s
   `test-fakes` as a dev-dependency for the controlled clocks.

## Section 13 findings for H1

- **#3 (listener identity before credentials are sent), H1's half.** The host's listeners are bound by the host on addresses the
  supervisor names (`--bind`, `--control`), and the supervisor owns the slot's sockets (R0). What H1 adds: (a) the host never sends
  a credential to a listener (it only serves), (b) the control listener authenticates the *caller* by the control key, which only
  the placer and the host hold (a process that merely sits on a port cannot answer a signed request with the host's identity,
  because the portal reads `placement_id`, `generation`, `invocation_id` from the answer **and** the supervisor's own journal
  decides which unit it started), and (c) a bind failure is typed 68, so a port already held by another process is a start
  failure, never a silent second owner. The *portal-side* proof that the process behind the port is the one the supervisor
  started (peer credentials on `/internal` calls, `SO_PEERCRED` on the supervisor socket) is R0/A1/E1's and is not claimed here.
- **#9 (one durable drain contract), H1's half.** H1 mounts no drain. The `/control/drain` slot, its single submission path and
  its reply are L1's (`DrainOrder` in T0's callback module is the type). H1 leaves the route unmounted rather than stubbing a reply,
  and the 404-behind-MAC rule above holds until L1 mounts it.
- **#14 (`/control/revoke` ownership), H1's half.** `/control/revoke` is H3's: it must mutate the link and revocation state that H3
  creates. H1 owns the listener, the authentication, the router and the nonce cache; H3 adds one route to `control::router`.
  The interface index lists `STATUS_PATH` only.

## Acceptance map

| Criterion | Tests |
| --- | --- |
| the frame on stdin | `descriptor_tests::a_frame_for_the_expected_placement_is_read_with_its_secrets_in_the_descriptor`, `placed_start::a_placed_host_starts_from_its_frame_reports_not_ready_and_leaks_no_canary` |
| a frame never closed, unreadable, empty, oversize, unknown field, wrong placement, missing key | `descriptor_tests::{a_pipe_the_placer_never_closes_is_refused_at_the_deadline_on_a_controlled_clock, an_unreadable_stdin_is_a_refused_frame, every_refusal_of_the_frame_maps_to_its_typed_exit}`, `placed_start::a_frame_the_host_refuses_exits_64_or_65_before_it_listens` |
| `--bind`, `--control`, `--expect-placement` | `options_tests::{a_placed_start_*, the_relaxed_custody_mode_*, a_malformed_placement_*}` (dev profile), `descriptor_tests::the_expect_argument_names_the_placement_the_frame_must_carry` |
| exit codes 64-73 | `descriptor_tests::{every_refusal_*, the_exit_of_each_start_failure_is_typed_or_one}` (64, 65, 68, non-typed 1), `placed_start::a_listener_that_cannot_bind_exits_68_and_names_which`. 66, 67, 69, 70, 73 are the engine's existing `ServeError::exit_code` mapping (tests in `store_fault_exit`); 71, 72 wait for S5 |
| `production` marker | `df-table build-profile` (`BUILD_PROFILE`); run by hand in the handoff; a development build refuses a placed start (`PlacedError::DevelopmentBuild`) |
| `/control/status` only | `control_status::only_the_status_route_is_mounted_and_an_unmounted_one_looks_like_an_unauthenticated_one`, `the_mac_covers_the_method_and_the_whole_target`, `placed_start::...` (no `/control` on the player listener) |
| HMAC with T0's `verify_request`, controlled clocks | `control_status::{every_unauthenticated_request_is_refused_and_recorded_without_its_values, the_clock_decides_the_skew_and_a_moved_clock_moves_it, a_full_nonce_cache_refuses_until_the_skew_window_passes_on_the_monotonic_clock}` |
| the custody start check | `custody_tests::*` (every fact, unreadable, drop-ins, preview, no value in a refusal), `descriptor_tests::{the_custody_check_comes_before_any_byte_of_the_frame_is_read, an_enforced_start_needs_an_https_origin_and_a_relaxed_one_takes_http}` |
| a canary absent from a **started** host, against a callback fake | `placed_start::a_placed_host_starts_from_its_frame_reports_not_ready_and_leaks_no_canary`: five canary secrets in the frame; the portal fake signs and reads `/control/status`; after the host stops, no canary is in what it announced, in the status body, in the telemetry store's records (with a positive control for `PLACEMENT host_started`) or in any file of the store. Also `descriptor_tests::each_start_gets_its_own_invocation_id_and_no_canary_shows_in_the_started_value` |
| `ready` waits on runner S5 (typed, not faked) | `control_status::the_host_is_never_ready_until_the_runner_composes_it` (no phase is ready, none terminal; engine false) |

The production-profile tests run with
`cargo test -p df-table-host --no-default-features --test placed_start`.

## Gaps, for the coordinator

- **Canary scope.** The test proves absence in announce lines, the control answer, the telemetry store (records and files) and the
  descriptor/start `Debug`. It cannot prove the absence from `/proc/<pid>/environ`, a core file after a dump-triggering crash or
  the supervisor journal: those are S1/R0 on the target host. The custody check is tested against fixtures, not a real dump.
- **Env keys remain in the backends** until H2 (`text`, `speech/limits`, `music/backend`, `guard`...) takes `HostCredentials`
  from the descriptor. H1 keeps the descriptor in `serve_started`'s control task only: the keys are not yet handed to any provider.
- **Outbound callback client** (heartbeat, `start_requested`, ...) is L1/A1/S5. H1's "callback fake" is the portal's side of the
  control listener; no outbound call exists to fake yet.
- **Custody exit code** (decision 3) and **`trace_parent` span** (decision 7).
- **Test support** `tests/support/placed_frame.rs` carries one module-level `allow(dead_code)`: it is shared by a unit test and
  three test binaries that each use part of it.
- **First stdin on Windows**: `tokio::io::stdin` reads on a blocking thread; a timed-out read leaves that thread until the process
  exits (it exits at once with 64).

## Round 1 (Sol: 2 blockers, 7 majors, 1 minor)

- **NoWorldOwner blocker.** Resolved by F2: the startup refusal and the `unowned-world` feature are gone; a production host starts not
  ready and refuses world writes until S5. The H1 tests no longer need the feature
  (`cargo test -p df-table-host --no-default-features --test placed_start`).
- **Custody passed on missing evidence.** The check now fails closed on: an empty `/proc/swaps`; any error listing the coredump
  drop-in directory or reading a drop-in or the main file (only "not found" is no evidence against, since both are optional); and
  adds the unit's own `MemorySwapMax=0` (`memory.swap.max` of the `0::` cgroup in `/proc/self/cgroup`, which must be found, not the
  root group, free of `..`, and read `0`). Tests: `custody_tests::{an_empty_swap_listing_is_no_evidence,
  the_unit_must_have_a_swap_limit_of_zero_and_the_evidence_must_be_found,
  a_drop_in_directory_or_file_that_cannot_be_read_refuses, a_missing_main_file_is_fine_when_a_drop_in_says_what_is_needed}`.
- **The stdin deadline bounded the future, not the process.** Stdin is now read on a thread of its own into wiped 16 KiB chunks
  (larger than the standard library's stdin buffer, so no unwiped copy is left there), and `main` leaves a failed placed start with
  `std::process::exit(code)` instead of returning into a runtime that waits for the read. Tests (the real binary, a held-open pipe):
  `placed_process::{a_pipe_the_placer_holds_open_does_not_hold_the_host_past_the_deadline, a_frame_for_another_placement_ends_the_process_with_its_typed_exit_at_once}`.
- **Control authentication used an empty body.** The handler reads the real body (at most 4 KiB, within 5 s) before verifying, so
  the MAC covers the digest of what was sent (`control_status::the_mac_covers_the_body_the_request_carries`; 413 over the bound).
- **`PlacedOptions` was constructible by anyone.** Its fields are private; `PlacedOptions::new` carries the loopback checks and
  the accessors read it (`options_tests::placed_options_cannot_be_made_with_addresses_the_command_line_would_refuse`).
- **A lost control listener was silent.** `serve_players_only` also waits on the control task; if it ends, the players are stopped at
  once, `PLACEMENT control_lost` is recorded and the host exits 68 (`PlacedError::ControlLost`)
  (`serve_tests::a_control_listener_that_stops_stops_the_host_with_its_typed_exit`).
- **The canary test could pass over an unreadable file.** The store scan panics on any unreadable directory or file and asserts the
  surfaces it inspects were read: the start record and its trace id in the store's records, the announce lines, the status body and
  a store file with bytes.
- **Index.** Complete for the H1 members Sol listed, plus H2's.
- **Startup tracing.** The start span is begun with `df_observe::begin` from the descriptor's `trace_parent` (`descriptor::start_context`)
  and the start line carries `trace=<trace id>` (`descriptor::trace_id_of`), so the host's records join the portal's trace even
  before the host installs a tracer bridge.
- **Custody exit.** `StartExit::CustodyRefused` (74) in `df-campaign` `table_link/status.rs`, with its test and index entry; the
  CLI usage says 64 to 74.
- **Marker.** `df-table build-profile` printed `production` for the test-only feature build; that feature is gone.

Not done: Sol's wish for the canary to be proved on a release-eligible child process that exchanges calls with an outbound callback
fake. The host has no outbound portal client until L1/A1/S5; the child-process tests above cover the stdin and exit behaviour, and
the in-process canary test covers what the started host writes.
