# Subsystem Implementation, Usage & Testing Status

Date: 2026-12-08
Sources: `planning/subsystem-architecture.md`, root `Cargo.toml`, and `crates/df-*/Cargo.toml`

## Summary

- **Total `df-*` subsystems tracked:** 53 (13 unused/superseded crates pruned on 2026-12-08: `df-launcher`, `df-audio`, `df-presentation`, `df-media`, `df-web`, `df-player`, `df-display`, `df-render`, `df-ui`, `df-testkit`, `df-engine`, `df-combat`, `df-intent`; archived at git branch/tag `archive/pre-prune-2026-12-08`)
- **Not implemented at all:** 0
- **Implemented but unwired from any live server/game binary:** 1 (`df-encounter`)
- **Zero unit tests on disk:** 0
- **Live E2E verified in browser / live servers:** Battle + Narrative gauntlet stack (`df-battle-host`, `df-battle-script`, `df-battlefield`, `df-battle-hand`, `df-battle-dice`, `df-narrative`, `df-protocol`, `df-rpc-bridge`, plus `df-world`, `df-experience`, and `POST /mcp` Toggle CRUD + structured `logs_query` on `df-table-host` and `df-battle-host`)

---

## Full Subsystem Matrix

| Subsystem | Planned? | Implemented? | Used in Live Binaries? | LOC | Unit Tests | Testing & Verification Status | Notes |
| --- | --- | --- | --- | ---: | ---: | --- | --- |
| `df-acceptance` | No (Added) | Yes | No (Standalone test crate) | 4,054 | 79 | Unit tests on disk; not run in session | Acceptance test harness |
| `df-account-app` | Yes | Yes | Yes (`df-hosted`, `df-portal`) | 45,143 | 565 | Unit tests on disk; not live-tested | WASM account web app |
| `df-ai` | Yes | Yes | Yes (`df-table-host`, `df-battle-host`, `df-hosted`, `df-server`) | 6,476 | 79 | Indirectly exercised; full suite not run | Validated AI/flavor service |
| `df-api` | Yes | Yes | Yes (`df-table-host`, `df-battle-host`, `df-tools`) | 4,030 | 47 | Unit tests on disk; not live-tested via RPC | RPC handlers & audience projection |
| `df-assets` | Yes | Yes | Yes (`df-table-host`, `df-battle-host`, `df-hosted`, `df-server`) | 19,041 | 230 | Unit tests on disk; not live-tested | Immutable durable media store |
| `df-auth` | Yes | Yes | Yes (`df-table-host`, `df-battle-host`, `df-hosted`, `df-server`) | 6,088 | 97 | Unit tests on disk; not live-tested | Identity, roles & capability policy |
| `df-battle-dice` | No (Added) | Yes | Yes (`df-battle-host`, `df-battlefield`) | 1,752 | 12 | Unit tests on disk; **live-verified** | 3D/server battle dice |
| `df-battle-hand` | No (Added) | Yes | Yes (`df-battle-host`) | 2,179 | 4 | **Tested (4/4) & live E2E verified** | WASM player phone hand UI |
| `df-battle-host` | No (Added) | Yes | Yes (Standalone binary `df-battle`) | 23,942 | 168 | **Focused suites passed & live E2E verified** | 3D battle & gauntlet server; audio/finishers not playback-verified |
| `df-battle-script` | No (Added) | Yes | Yes (`df-battle-host`, `df-table-host`) | 3,598 | 28 | **Unit-tested & live E2E verified** | Server-only Lua ECS battle scripting host |
| `df-battlefield` | No (Added) | Yes | Yes (`df-battle-host`) | 38,832 | 232 | **192/193 passed & live E2E verified** | WASM 3D Gaussian-splat TV client; 1 pre-existing `sprites_tests` failure |
| `df-campaign` | Yes | Yes | Yes (`df-table-host`, `df-battle-host`, `df-hosted`) | 27,607 | 301 | Unit tests on disk; not live-tested | Campaigns, invites, lobby, display pairing |
| `df-campaign-wire` | Yes | Yes | Yes (`df-table-host`, `df-battle-host`, `df-hosted`) | 1,652 | 15 | Unit tests on disk; not live-tested | Shared campaign wire DTOs |
| `df-client` | Yes | Yes | Yes (`df-tools`) | 4,063 | 63 | Unit tests on disk; not live-tested | Browser RPC/view/asset client |
| `df-commerce` | Yes | Yes | Yes (`df-hosted`, `df-server`, `df-tools`) | 16,863 | 137 | Unit tests on disk; not live-tested | Customer/tenant, entitlement & spend policy |
| `df-content` | Yes | Yes | Yes (`df-table-host`, `df-battle-host`, `df-tools`) | 10,209 | 145 | Unit tests on disk; indirectly exercised | Versioned campaign/rules catalogs |
| `df-customer` | Yes | Yes | Yes (`df-hosted`, `df-server`, `df-tools`) | 20,104 | 89 | Unit tests on disk; not live-tested | Native customer account facade |
| `df-encounter` | Yes | Yes | **No (Only `df-tools`)** | 5,536 | 52 | Unit tests on disk; **unwired from live game** | Encounter preparation director |
| `df-experience` | Yes | Yes | Yes (`df-table-host`) | 3,637 | 58 | **Tested & wired into `df-table-host` (`world_experience.rs`)** | Macro pacing, beat cooldowns & voluntary player spotlight fairness |
| `df-finance` | Yes | Yes | Yes (`df-hosted`, `df-server`, `df-tools`) | 26,450 | 214 | Unit tests on disk; not live-tested | Ledger, journal, lots, pots & settlement |
| `df-google` | No (Added) | Yes | Yes (`df-hosted`) | 2,321 | 34 | Unit tests on disk; not live-tested | Google OAuth identity adapter |
| `df-hosted` | No (Added) | Yes | Yes (Standalone binary) | 40,543 | 293 | Unit tests on disk; not live-tested | Hosted portal/account/billing server binary |
| `df-imagery` | No (Added) | Yes | Yes (`df-table-host`, `df-battle-host`, `df-hosted`, `df-server`) | 90,436 | 961 | Unit tests on disk; not live-tested | Image/plate generation & media pipeline |
| `df-interaction` | Yes | Yes | Yes (Transitive via `df-ai` in `df-table-host`, `df-battle-host`, `df-hosted`, `df-server`) | 7,209 | 69 | Unit tests on disk; not live-tested | NPC cognition, social policy & obligations |
| `df-knowledge` | Yes | Yes | Yes (Transitive via `df-narrative` / `df-interaction`) | 5,070 | 61 | Unit tests on disk; indirectly exercised | Witness provenance, beliefs & rumor policy |
| `df-locale` | Yes | Yes | Yes (`df-tools`) | 2,695 | 38 | Unit tests on disk; not live-tested | Localization catalogs & negotiation |
| `df-model` | Yes | Yes | Yes (All server & web stacks) | 7,799 | 75 | Unit tests on disk; indirectly exercised | Shared domain state, commands & effects |
| `df-narrative` | Yes | Yes | Yes (`df-table-host`, `df-battle-host`, `df-tools`) | 9,966 | 80 | **Tested & live E2E verified** | Story arcs, beats, hooks & `combat_bridge` |
| `df-observe` | Yes | Yes | Yes (All server & web stacks) | 5,890 | 53 | Unit tests on disk; indirectly exercised | Shared OTEL logging/tracing conventions |
| `df-persistence` | Yes | Yes | Yes (`df-hosted`, `df-server`, `df-tools`) | 111,493 | 592 | Unit tests on disk; **not live-tested against Postgres** | PostgreSQL adapters & migrations |
| `df-playground` | No (Added) | Yes | Yes (`df-table-host`, `df-battle-host`) | 72,803 | 907 | Unit tests on disk; not live-tested in session | WASM table playground UI |
| `df-portal` | Yes | Yes | Yes (`df-hosted`) | 32,834 | 278 | Unit tests on disk; not live-tested | Server-rendered customer portal routes/HTML |
| `df-protocol` | Yes | Yes | Yes (`df-table-host`, `df-battle-host`, `df-tools`) | 958 | 27 | Unit tests on disk; not live-tested | Protobuf & generated RPC schemas |
| `df-provider-api` | Yes | Yes | Yes (`df-table-host`, `df-battle-host`, `df-hosted`, `df-server`) | 7,507 | 70 | Unit tests on disk; indirectly exercised | Provider ports, budgets & recording traits |
| `df-providers` | Yes | Yes | Yes (`df-table-host`, `df-battle-host`, `df-hosted`, `df-server`) | 22,569 | 215 | Unit tests on disk; not live-tested against vendors | Vendor HTTP adapters |
| `df-qr` | No (Added) | Yes | Yes (`df-table-host`, `df-battle-host`, `df-hosted`) | 72 | 3 | Unit tests on disk; not live-tested | QR code helper for pairing/portal |
| `df-rig` | No (Added) | Yes | Yes (`df-battle-host`, `df-battlefield`) | 2,959 | 17 | Unit tests on disk; indirectly exercised | Character rig/animation support for 3D battle |
| `df-rpc-bridge` | Yes | Yes | Yes (`df-battle-host`, `df-battle-hand`, `df-battlefield`, `df-tools`) | 28,770 | 112 | **Live-wired (`/battle/grpc`) & `grpc_tests` passing** | Native/WASM gRPC-over-WebSocket binary tunnel |
| `df-rules` | Yes | Yes | Yes (`df-table-host`, `df-battle-host`, `df-tools`) | 45,560 | 525 | Unit tests on disk; indirectly exercised | Pure 2024 5e D&D mechanics & spatial rules |
| `df-runner` | Yes | Yes | Yes (Standalone binary `df-runner` for `Dockerfile` runner target) | 1,860 | 17 | **Tested (16/16) & clippy clean** | Isolated campaign runtime Docker runner; fail-closed CLI until unix-socket proxy transport is wired |
| `df-scene-layout` | No (Added) | Yes | Yes (`df-table-host`, `df-battle-host`) | 1,288 | 17 | Unit tests on disk; not live-tested | Scene layout calculations for table/playground |
| `df-server` | Yes | Yes | Yes (Standalone binary `df-server` for `Dockerfile` roles) | 7,250 | 73 | **Tested & `--no-default-features` prod clippy/CLI verified** | Wired `composition_registry`, `deployment`, `shutdown_policy`, `SIGINT`/`SIGTERM` drain; `migrate` fail-closed until runner wired |
| `df-session` | Yes | Yes | Yes (`df-hosted`, `df-server`, `df-tools`) | 11,621 | 169 | Unit tests on disk; not live-tested | Session actor, durable decisions & subscriptions |
| `df-support` | No (Added) | Yes | Yes (`df-hosted`, `df-server`, `df-tools`) | 2,948 | 23 | Unit tests on disk; not live-tested | Support tooling/endpoints |
| `df-table` | No (Added) | Yes | Yes (`df-table-host`, `df-battle-host`) | 73,306 | 1,071 | Unit tests on disk; not live-tested in session | Core tabletop session logic; contains 2 `todo!()`/`unimplemented!()` |
| `df-table-host` | No (Added) | Yes | Yes (Standalone binary `df-table` & dep of `df-battle-host`) | 275,248 | 2,850 | **Focused `persona::story` & `battle_bridge` tested**; full live table↔battle round-trip not E2E-tested | Main tabletop host binary |
| `df-telemetry` | Yes | Yes | Yes (`df-table-host`, `df-battle-host`, `df-hosted`, `df-tools`, standalone bin) | 6,395 | 41 | Unit tests on disk; standalone OTLP SQLite ingestion not live-tested | OTLP ingestion, spool & SQLite telemetry writer |
| `df-tempo` | Yes | Yes | Yes (`df-table-host`, `df-battle-host`, `df-tools`) | 4,572 | 66 | Unit tests on disk; indirectly exercised | Continuous moment intensity & impulse engine |
| `df-tools` | Yes | Yes | Yes (Standalone CLI/WASM tool) | 13,588 | 97 | Unit tests on disk; not run in session | `dfctl`/xtask build, preview & media tools |
| `df-types` | Yes | Yes | Yes (All server & web stacks) | 1,745 | 26 | Unit tests on disk; indirectly exercised | Core IDs, revisions, units & provenance |
| `df-workflow` | Yes | Yes | Yes (Standalone CLI binary `df-workflow`) | 2,500 | 5 | **Tested (5/5) & clippy `-D warnings` clean** | SQLite queue, devlog, escalation/round-cap rules & safe `artifacts/tmp` cleanup |
| `df-workos` | Yes | Yes | Yes (`df-hosted`) | 1,926 | 20 | Unit tests on disk; not live-tested | WorkOS User Management identity adapter |
| `df-world` | Yes | Yes | Yes (`df-table-host`, `df-tools`) | 4,842 | 66 | **Tested (80/80) & wired into `df-table-host` (`world_experience.rs`)** | World causality, due events, NPC schedules & environmental deltas |

---

## Key Gaps & Follow-Up Targets

1. **Remaining Unwired Director:** `df-encounter` (multi-mode non-combat challenges: chases, hazards, puzzles) is built and tested, ready to wire into `df-table-host` when needed.
2. **Unverified Live Stacks:**
   - Full `df-table-host` ↔ `df-battle-host` live browser transition (narrative table → 3D combat → back to table).
   - Live audio playback (TTS, battle music, SFX) and finisher video clips.
   - Hosted platform stack (`df-hosted` / `df-server` / `df-persistence` / `df-portal` / `df-account-app` / `df-workos` / `df-google`) against PostgreSQL and real browser flows.
3. **Known Failing Test:** `df-battlefield` has 1 pre-existing failing unit test (`sprites_tests::a_small_creature_stands_a_little_shorter_than_a_medium_one_not_a_speck` at `crates/df-battlefield/src/sprites_tests.rs:132`).
