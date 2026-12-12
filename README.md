# DungeonFlux

AI-powered tabletop adventures for a shared screen and each player's phone.

[Website](https://dungeonflux.com) · [X](https://x.com/DungeonFluxGame) · [Facebook](https://www.facebook.com/profile.php?id=61595900670341) · [Issues](https://github.com/dungeonfluxgame/dungeonfluxGame/issues)

**Status:** Active development; the local game is playable. Hosted accounts and billing are in development and are not deployed.

DungeonFlux is an AI Storyteller for a living-room table. The adventure plays on a
shared TV or laptop display, and each player joins from their own phone, tablet or
laptop. A Rust server owns the story, the dice and the rules, which follow the D&D
SRD 5.2.1. The look is photographic: scenes, people and places are generated to read
like a live-action fantasy TV drama.

The project is in active development. A local game is playable end to end on a
development machine, but there is no packaged release. Hosted account work is underway
in `df-hosted`, `df-portal` and `df-customer`: PostgreSQL accounts and email verification
are in development, with Stripe top-ups in test mode and PayPal and Google sign-in in
progress. The service is not deployed, and production sign-up shows the message "coming soon".
The site publishes customer prices per table-hour at [pricing](docs/pricing/index.html).

## What works today

- Two live local Rust game servers (`df-table` from `df-table-host` for tabletop narrative play
  and `df-battle` from `df-battle-host` for 3D Gaussian-splat combat and the 5-wave high-level
  *Crucible of the Ashen Crown* gauntlet), with a shared TV display (`df-battlefield` /
  `df-playground`) and responsive player phone screens (`df-battle-hand` / `df-playground`).
- 3D battle character and weapon pipeline: async Tripo H3.5 + Meshy `+Z` character rigs,
  29 Mixamo class/race/style animation clips, Universal Weapon Rigging (`df-rig`) with
  20 SRD weapons, pre-compressed Brotli/Gzip WASM delivery, WebP media caching, and optional
  Living Storyboard Collage Mode on the TV stage.
- Real-time **gRPC-over-WebSocket** state streaming (`df-protocol` `BattleService` +
  `df-rpc-bridge` mounted at `/battle/grpc`) replacing HTTP polling on both the 3D TV and phone
  hand WASM clients.
- Structured NPC backstories (`history`, `interests`, `values`, `sore_spots`, bonds, held
  secrets), live world simulation (`df-world` due events, NPC schedules, environmental deltas),
  and macro pacing / player spotlight fairness (`df-experience`) wired into `df-table-host`.
- Structured `df-observe` logging and a JSON-RPC 2.0 **MCP server (`POST /mcp`)** on both
  `df-table` and `df-battle` exposing full CRUD for runtime toggles (`toggle_list`, `toggle_get`,
  `toggle_create`, `toggle_update`, `toggle_delete`) plus live `logs_query`.
- SRD 5.2.1 rules, server-authoritative dice, server-only Lua ECS battle scripting
  (`df-battle-script`), optional spoken narration/voices/music/images, and the Rust SQLite
  workflow CLI (`df-workflow`).
- Production server composition (`df-server` + `df-runner`) wired for Docker deployment
  (`control-plane`, `campaign-runtime`, `egress`, `migrate`, `healthcheck`, `config check`).

What is still in progress: deployed hosted play, production sign-in/billing, live PostgreSQL
migration/portal E2E qualification, live audio/TTS playback verification, and full
`df-table-host` ↔ `df-battle-host` browser round-trip E2E. Detailed crate status is in
[planning/subsystem-status.md](planning/subsystem-status.md), open bugs in
[planning/issue-triage.md](planning/issue-triage.md), and delivery order in
[planning/implementation-roadmap.md](planning/implementation-roadmap.md).

## Run it locally

Prerequisites, from the scripts and `rust-toolchain.toml`:

- Rust 1.98.1 with the `wasm32-unknown-unknown` target (pinned in `rust-toolchain.toml`).
- `wasm-bindgen` 0.2.129 (the run script refuses any other version).
- PostgreSQL 18.6 built locally by `development/postgres.sh setup`, which downloads
  the official source archive, checks its SHA256 and installs under `artifacts/`.
- A POSIX shell (Git Bash on Windows), plus Python 3 for helper scripts.

The run script keeps its own `rustup` and `cargo` homes under `artifacts/cache/` and
builds with `--offline --locked`, so dependencies must already be fetched there. A
from-scratch bootstrap is not scripted.

```sh
development/run-gameplay.sh
```

The script builds the server and the wasm client, starts PostgreSQL if needed, and
prints a `READY` line. Open the `display` URL on the shared screen and the `player`
URL in a browser tab or on a phone. Ctrl-C stops the server. Useful flags:

```sh
development/run-gameplay.sh --print-config      # show nonsecret launch inputs, start nothing
development/run-gameplay.sh --lan               # let phones on your network join
development/run-gameplay.sh --no-build --database <name>   # resume a saved game
development/run-gameplay.sh --harbor            # the fixed harbor adventure
development/run-gameplay.sh --campaign <id>     # a persistent campaign
```

Every flag and environment variable is listed in the
[launch and configuration reference](development/launch-reference.md), and the play
walkthrough is in [development/README.md](development/README.md#play-the-game-locally).
The local preview has no accounts: anyone on your network with the room code can take a
seat, so use it on a network you trust.

### Provider keys

With no keys the game still runs; features that need a provider stay off. Keys go in the
Git-ignored `.env` at the repository root or in your shell environment. The names the code reads:

| Variable | Used for |
| --- | --- |
| `OPENAI_API_KEY` | Storyteller, story memory, scene pictures, character portraits |
| `ELEVENLABS_API_KEY` | Narration voices, music, speech input |
| `DF_JEV_API_KEY` | Reading player actions, sorting portrait requests |
| `FAL_KEY` (or `DF_FAL_KEY`) | Generated video clips, the FLUX picture option |
| `BFL_API_KEY` | Alternate portrait route for mature character appearances |
| `TRIPO_API_KEY` / `MESHY_API_KEY` | Async 3D hero character rig generation (`+Z` forward GLB) |
| `WORLDLABS_API_KEY` | Explorable 3D places |

Never commit keys or paste them into logs. Generated video is off by default.

## Architecture

```text
Player phones and shared display (Rust compiled to WebAssembly)
      |  generated protobuf RPC over one binary WebSocket
      v
Rust server: authorization -> session owner -> rules and engine
      |                                  |
      | PostgreSQL commit                | committed effect intents
      v                                  v
Durable game state                 AI and media services -> provider ports
      |                                  |
      +-------- permitted views, audio and assets --------> clients

Instrumentation -> OpenTelemetry spans and logs -> telemetry store
```

Key rules:

- The server is authoritative. It owns state, dice, legal actions, rules outcomes and
  AI orchestration, and filters private information before building a view.
- Clients are thin Rust/WebAssembly presenters. They send input and show
  server-confirmed results; they never duplicate rules or receive data to hide. Only
  generated glue is JavaScript.
- Transport is gRPC over a binary WebSocket, ported from the GoGRPCBridge idea
  (`df-rpc-bridge`, tonic and prost).
- One session owner serializes decisions, and PostgreSQL commits state and effect
  intents atomically. The design requires that replaying a saved game never calls a
  model or repeats a paid generation (see runtime reliability).
- Telemetry follows OpenTelemetry conventions (`df-observe`, `df-telemetry`).

`crates/` holds the workspace crates; each keeps its internals private behind a small typed
boundary, and the [crate map](planning/subsystem-architecture.md) is authoritative.

| Role | Crates |
| --- | --- |
| Foundations | `df-types`, `df-model`, `df-content`, `df-locale` |
| Rules and encounter | `df-rules`, `df-encounter` |
| Commercial and hosted platform | `df-commerce`, `df-finance`, `df-customer`, `df-portal`, `df-account-app`, `df-workos`, `df-google`, `df-campaign`, `df-campaign-wire`, `df-support`, `df-qr`, `df-hosted` |
| World, pacing and narrative | `df-world`, `df-knowledge`, `df-interaction`, `df-narrative`, `df-experience`, `df-tempo` |
| Tabletop and 3D battle | `df-table`, `df-table-host`, `df-playground`, `df-scene-layout`, `df-battle-host`, `df-battle-script`, `df-battlefield`, `df-battle-hand`, `df-battle-dice`, `df-rig` |
| Session, API and deployment | `df-auth`, `df-session`, `df-api`, `df-server`, `df-runner` |
| gRPC-over-WebSocket transport | `df-protocol`, `df-rpc-bridge`, `df-client` |
| AI, media and storage | `df-provider-api`, `df-providers`, `df-ai`, `df-imagery`, `df-assets`, `df-persistence` |
| Telemetry and workflow | `df-observe`, `df-telemetry`, `df-workflow` |
| Tools and acceptance | `df-tools`, `df-acceptance` |

Design documents that explain the larger pieces: [client architecture](planning/client-architecture.md),
[narrative engine](planning/narrative-engine.md), [interaction engine](planning/interaction-engine.md),
[tempo engine](planning/tempo-engine.md), [asset engine](planning/asset-engine.md),
[RPC transport](planning/rpc-transport.md), [storage](planning/storage-architecture.md),
[observability](planning/observability.md) and [runtime reliability](planning/runtime-reliability.md).
An LLM only expresses narration and dialogue that the rules engine and story directors
have already validated; it never decides dice or outcomes.

## Rules

The game targets the 2024 fifth-edition rules and uses the System Reference Document
5.2.1 as its source for species, creatures and mechanics; the PDF is kept in
`development/rules-sources/`. The SRD is a subset of the full rulebooks, so full
standard coverage is a goal tracked in [rules coverage](planning/rules-coverage.md) and
[rules support](planning/rules-support.md), not a current claim. Content that departs
from SRD values is flagged as custom rules in the game.

This work includes material from the System Reference Document 5.2.1 by Wizards of the
Coast LLC (https://www.dndbeyond.com/srd). The SRD 5.2.1 is licensed under Creative
Commons Attribution 4.0 International (https://creativecommons.org/licenses/by/4.0/legalcode).

## Development

Read [AGENTS.md](AGENTS.md), [coding style](planning/coding-style.md), and the
[Rust style guide](planning/rust-style-guide.md) before changing code. The style is
mandatory: explicit names, private crate internals, typed errors, bounded async work,
no dead code, LF endings, and rustfmt from the root `rustfmt.toml`. Application and UI
code stays Rust (with server-only Lua battle scripts under `assets/battle/`).

Use the shared [developer tooling guide](development/tooling.md) for the Rust
workspace commands, focused `df-tools` tests, local PostgreSQL setup, and optional
pre-commit formatting check.

```sh
cargo check --workspace
cargo build -p df-table-host --bin df-table -p df-battle-host --bin df-battle
cargo build -p df-battlefield -p df-battle-hand --lib --target wasm32-unknown-unknown --profile battle-wasm
cargo check -p df-server --no-default-features
cargo clippy -p <crate> --all-targets -- -D warnings
cargo test -p <crate>
```

Test caveats:

- `df-tools` has thousands of tests. Run filtered tests only, for example
  `cargo test -p df-tools --lib <name-filter>`, as the coding style requires. The full
  `df-tools` suite currently has a known crash, so do not rely on it.
- Tests must not sleep, spend money on providers or leave processes behind.
- `python development/test-launch-settings.py` checks the launch scripts with fake
  tools; it does not start PostgreSQL or call providers.

Where things live:

| Path | Contents |
| --- | --- |
| `planning/` | Design documents; start at [planning/README.md](planning/README.md) |
| `development/` | Run and launch scripts, dev CLI notes, schemas, browser checks |
| `ADR/` | Decisions on workflow, resources, devlog and evaluation |
| `content/` | Adventure tables, packs, voice casting, pricing data |
| `config/` | Local server settings (`dungeonflux.example.toml` is the clean copy) |
| `assets/` | Battle Lua rules/scripts, 3D models/audio, and playground UI assets |
| `deploy/` | Dockerfiles, compose stacks, config templates, and qualification scripts |
| `docs/` | The static project site |
| `CHANGELOG.md` | Integrated commits in six-hour blocks |

## Status and roadmap

The [implementation roadmap](planning/implementation-roadmap.md) orders remaining work.
The project is still in development, with broader rules coverage, campaign continuity,
production service readiness and optional video fidelity among the open work. Open bugs are listed in
[planning/issue-triage.md](planning/issue-triage.md), and recent work is in
[CHANGELOG.md](CHANGELOG.md). Concurrency and latency findings are in
[server concurrency research](planning/server-concurrency-research.md).

Optional provider features use provider keys. Billing is available in test mode only;
the customer prices published on the site are listed [here](docs/pricing/index.html).

## License

DungeonFlux is licensed under the MIT License. Copyright (c) 2026 The DungeonFlux
authors. See [LICENSE](LICENSE) for the full terms. Third-party code is credited in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md); the [dependency license
policy](planning/dependency-license-policy.md) covers dependencies.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for build and test commands, the contribution
process and the project gate.

## Security

Please report vulnerabilities privately. See [SECURITY.md](SECURITY.md) for reporting
options and what to include.

## Community and support

Follow [DungeonFlux on X](https://x.com/DungeonFluxGame) and [Facebook](https://www.facebook.com/profile.php?id=61595900670341),
visit [dungeonflux.com](https://dungeonflux.com), or contact
[support@dungeonflux.com](mailto:support@dungeonflux.com). Use [GitHub issues](https://github.com/dungeonfluxgame/dungeonfluxGame/issues) for public project work.
