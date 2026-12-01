# Continuation — 2026-12-01 account, admin and live-tables session

Where the work on branch `phone-client` stands at the end of the 2026-11-30 / 2026-12-01 session, and what to pick up next.
(The earlier 2026-10-18 battle play-test notes this file held are in git history, commit `f2af44f7`.)

## Pick up here

**Live tables D1** ([#2024](https://github.com/dungeonfluxgame/dungeonfluxGame/issues/2024)), the read-only console page of
running tables. Design: `planning/live-tables.md` (revision 4, passed an Opus critic on round 4). Stopped part way:

- **Done, compiles, NOT run:** migration `0091_table_operator_reads.sql` (`intent_at` with its CHECK and backfill, the
  intent functions setting and clearing it, the reads `table_operator_fleet`, `table_operator_tables`,
  `table_operator_placements`, `table_operator_commands`, granted to `df_table_placer`; registered in
  `crates/df-hosted/src/database.rs` and `crates/df-persistence/tests/runtime_support/mod.rs`); the typed client
  `crates/df-hosted/src/table_placement_operator.rs`; three PostgreSQL tests at the end of
  `crates/df-hosted/src/table_placement_tests.rs` and the four reads in its grant allowlist test.
- **Blocker first:** [#2023](https://github.com/dungeonfluxgame/dungeonfluxGame/issues/2023). Every df-hosted PostgreSQL test
  panics at `database.rs:114` because the test price catalog is read from `content/customer-prices.json` relative to the
  working directory (the crate directory under `cargo test`). Fix it with `CARGO_MANIFEST_DIR`, then run
  `cargo test -p df-hosted --lib table_placement` and fix what fails in 0091 and the client. Until then 0091 is unverified
  SQL in the hosted migration list.

Then, in order (details in #2024 and `planning/live-tables.md` section 7):

1. Store capability `TableInspect` (18): account-store migration widening the grant CHECK, `OperatorCapability`,
   `OperatorCapabilities` limit, `content/staff-roles.json` (`support`, `admin`), console mapping in
   `crates/df-portal/src/app_api/staff.rs`.
2. `app_api::ports::OperatorTables` (`list`, `detail`), health (2.4) in Rust on the database clock, sort and filter; routes
   `GET /app/api/admin/tables` and `/tables/{session_id}`; hosted adapter answering `Unavailable` until A1 opens the
   directory; fake over `FakePlacement` (`crates/df-portal/src/app_api/fakes/placement.rs`).
3. Console pages (`crates/df-account-app/src/view/admin/tables.rs`, nav, copy, account-detail link) with state and view tests
   (a Haiku helper with a focused brief did this kind of page well; see `artifacts/tmp/phase-c-ui/brief.md` for the shape).
4. Opus critic review; browser check at 1280 and 375 px in the preview; `planning/built-interfaces.md` entries; an as-built
   section in `planning/live-tables.md`.

Later: D2 staff actions ([#2025](https://github.com/dungeonfluxgame/dungeonfluxGame/issues/2025), needs A1, R1, L1 for
hosted), D3 `Unknown` units, machine drain and table alerts
([#2026](https://github.com/dungeonfluxgame/dungeonfluxGame/issues/2026)).

## Done this session (all pushed to `origin/phone-client`)

| Commit | What |
| --- | --- |
| `a2f66de8`, `95c171d5`, `ef5141ea` | Admin controls phase B: reset profile, delete and restore, child deletion, suspension records and tombstone, money check, console screens |
| `0a710ba2` | Admin controls phase C: reverse a suspend, an unsuspend or a staff deletion from the audit log, pinned to the exact state |
| `4da28a49` | Console tables wrap long ids inside their cell at phone width |
| `b1f703b4` | `planning/live-tables.md`, the live-tables design (admin phase D) |
| (this commit) | Live tables D1 work in progress, the issues below, this note |

Other open follow-ups: [#2027](https://github.com/dungeonfluxgame/dungeonfluxGame/issues/2027) (two untested reverse
cases), i18n step 2 (error messages) and the remaining #2022 gaps.

## How to run and check

- Build lane `artifacts/build/launcher`. PostgreSQL for tests on port 55911 (`DUNGEONFLUX_ACCOUNTS_PG_PORT=55911`); run one
  suite at a time (a few role and TLS tests are flaky under contention and pass alone).
- Account web bundle: `LANE=artifacts/build/launcher bash artifacts/tmp/prod/build-account-app.sh` (CSS only: concatenate
  `crates/df-account-app/web/css/{base,customer,campaign,admin}.css` into `artifacts/build/account-app-web/assets/app.css`).
- Preview: `cargo build -p df-portal --features test-fakes --example account_app_preview`, then
  `DF_PREVIEW_IGNORE_STDIN=1 DF_PREVIEW_PLACEMENT=1 DF_SRD_MANIFEST=content/srd-5.2.1/manifest.json
  artifacts/build/launcher/debug/examples/account_app_preview.exe artifacts/build/account-app-web 8800 docs`, at
  `http://127.0.0.1:8800`. The staff code comes from `/preview/staff-code?email=ops@example.test`; account ids change on
  each restart (find them with `/app/api/admin/accounts?query=…`). Table scenarios: `/preview/placement`.
- Before a commit: `py -3 development/hygiene-check.py` (RESULT PASS), rustfmt on changed files, clippy for the touched
  crates (native, and `wasm32-unknown-unknown` for df-account-app).

## Working rules used this session

- The coordinator does the work and commits; an Opus critic reviews design and code for scope and quality (up to about
  four rounds per note); Haiku helpers take small, clearly briefed jobs. No git worktrees.
- Commits go to `phone-client` and are pushed, never to `main`.
