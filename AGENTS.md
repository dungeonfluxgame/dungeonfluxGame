# AGENTS.md

## Tooling quick start

Use [development/tooling.md](development/tooling.md) for the shared local commands
(`check`, focused `test`, `fmt`, `lint`, `wasm`, `test-tools`, and `run`) and
[development/scripts/fast-dev.ps1](development/scripts/fast-dev.ps1) for fast local Windows
iteration. Read `planning/coding-style.md` for mandatory verification and use the pinned
`rust-toolchain.toml`; local helpers do not replace the lane gate or coordinator review. The
coordinator owns integration, commits, and `CHANGELOG.md`. Product version impact and release steps
are in [planning/versioning-policy.md](planning/versioning-policy.md).

### Fast Local Iteration (Build, Run, Zero-Recompile Lua/MCP & Testing)

#### 1. Fast Compile Paths

- **Linker & WASM stack (`.cargo/config.toml`):** Windows targets link with `rust-lld`, and
  `wasm32-unknown-unknown` sets a 4 MiB shadow stack (`-C link-arg=-z -C link-arg=stack-size=4194304`)
  so non-LTO dev WASM builds never trap on the 1 MiB default stack.
- **Fast local profiles (`Cargo.toml`):**
  - `--profile dev-fast`: native iteration (`opt-level = 1`, `debug = false`, `lto = false`,
    `codegen-units = 256`, `incremental = true`) — skips Windows `.pdb` bloat and links rapidly.
  - `--profile playground-wasm-dev`: fast incremental WASM for `df-playground` / `df-account-app`
    (inherits `battle-wasm-dev`).
  - `--profile battle-wasm-dev`: default local profile in `development/battle.sh` (`opt-level = 1`,
    `debug = false`, `lto = false`, `codegen-units = 16`, `incremental = true`). Use
    `DF_BATTLE_WASM_PROFILE=battle-wasm` only for release/production bundles.
- **Single-crate type-check without linking:** Prefer `cargo check -p <crate>` (e.g.,
  `cargo check -p df-table-host -p df-roleplay-script`) while iterating on Rust types.
- **Fast dev helper (`development/scripts/fast-dev.ps1`, PowerShell 5.1):**
  ```powershell
  powershell -NoProfile -ExecutionPolicy Bypass -File development\scripts\fast-dev.ps1 -Task check-host
  powershell -NoProfile -ExecutionPolicy Bypass -File development\scripts\fast-dev.ps1 -Task check-wasm
  powershell -NoProfile -ExecutionPolicy Bypass -File development\scripts\fast-dev.ps1 -Task build-table -Deploy
  powershell -NoProfile -ExecutionPolicy Bypass -File development\scripts\fast-dev.ps1 -Task build-playground-wasm
  powershell -NoProfile -ExecutionPolicy Bypass -File development\scripts\fast-dev.ps1 -Task test-lua
  powershell -NoProfile -ExecutionPolicy Bypass -File development\scripts\fast-dev.ps1 -Task test-fast
  powershell -NoProfile -ExecutionPolicy Bypass -File development\scripts\fast-dev.ps1 -Task prune
  ```
  - `-Deploy` on `build-table` copies `<target>\dev-fast\df-table.exe` to
    `artifacts\runtime\df-table.exe`.
  - `build-playground-wasm` outputs `wasm-bindgen --target web --no-typescript` into
    `artifacts/playground/pkg` (default `--package` dir of `df-table`; override with `-OutDir`).
  - **Low-disk safety:** Add `-LowDisk` to set `CARGO_INCREMENTAL=0` and build in a disposable
    `CARGO_TARGET_DIR` under `artifacts\tmp\fast-dev\` that is automatically deleted on exit.

#### 2. Running Locally

- **Default local AI backends = Codex CLI (NEVER paid OpenAI API):** Always run `df-table` with
  `DF_TEXT_BACKEND=codex`, `DF_IMAGERY_BACKEND=codex-cli`, `DF_TEXT_CODEX_EXECUTABLE`,
  `DF_IMAGERY_CODEX_EXECUTABLE`, and dedicated config-free `CODEX_HOME` (configured as defaults in
  `.env`). Never override `DF_IMAGERY_BACKEND=openai` or route local dev chat through
  `OPENAI_API_KEY`.
- **Start `df-table` (PowerShell 5.1):**
  ```powershell
  # Load non-OpenAI defaults from .env if needed, then enforce Codex CLI and Roleplay Lua
  $env:DF_TEXT_BACKEND = "codex"
  $env:DF_IMAGERY_BACKEND = "codex-cli"
  $env:DF_TEXT_CODEX_EXECUTABLE = if ($env:DF_TEXT_CODEX_EXECUTABLE) { $env:DF_TEXT_CODEX_EXECUTABLE } else { "codex" }
  $env:DF_IMAGERY_CODEX_EXECUTABLE = if ($env:DF_IMAGERY_CODEX_EXECUTABLE) { $env:DF_IMAGERY_CODEX_EXECUTABLE } else { "codex" }
  $env:CODEX_HOME = if ($env:CODEX_HOME) { $env:CODEX_HOME } else { Join-Path $env:USERPROFILE ".codex-df" }
  Remove-Item Env:OPENAI_API_KEY -ErrorAction SilentlyContinue

  $env:DF_ROLEPLAY_LUA = "true"
  $env:DF_ROLEPLAY_SCRIPTS_DIR = "assets/roleplay/scripts"
  $env:DF_SRD_MANIFEST = "content/srd-5.2.1/manifest.json"

  .\artifacts\runtime\df-table.exe serve --port 7878 --players 7879
  ```
  - Loopback dev/TV/Playground: `http://127.0.0.1:7878/playground` and `http://127.0.0.1:7878/tv`.
  - LAN phones: `http://<LAN-IP>:7879/play` (QR approval at `http://127.0.0.1:7878/playground/phone-link`).
- **Start `df-battle` (3D tactical combat):**
  - All local CounterSplat/SuperSplat `.sog` levels live in the gitignored/Docker-ignored folder
    `assets/battle/levels/` (auto-selected by `development/battle.sh`).
  - Standalone battle host (port `7890`): `bash development/battle.sh run` (or `build` / `serve`).
  - Full 1-6 player combined stack (`df-battle` + `df-table` + same-origin `/battle` proxy + 6
    starter heroes): `powershell -NoProfile -ExecutionPolicy Bypass -File development\start-playtest.ps1`.

#### 3. Zero-Recompile Runtime Iteration (Lua CRUD, Toggles & MCP)

- **Prefer Lua (`assets/battle/` and `assets/roleplay/scripts/`) for gameplay, narrative policies,
  TV HUD, staging, encounters, presets, and tuning:** Saved Lua edits hot-reload live in
  `df-battle` and `df-table` (`RoleplayLuaEngine` + `ScriptWatch`) with zero Rust compilation.
  - **Permanent UI & Roleplay Lua Rules (owner decision):**
    - **NEVER show persistent name tags / nameplate pills on TV stage figures**
      (`show_stage_nameplates = false` default, controlled via Lua
      `assets/roleplay/scripts/config.lua` / `ui.lua`).
    - **All TV HUD widgets (world clock design/layout, status badges, crowd staging) and
      fast-iterating narrative/turn/journal/prompt policies MUST be exposed through hot-reloadable
      Lua APIs in `assets/roleplay/scripts/`**, never buried as hardcoded Rust constants requiring
      a 6-minute recompile.
- **Dev-mode HTTP endpoints on `df-table` (`http://127.0.0.1:7878`, loopback `dev-surfaces`):**
  - `GET /dev/roleplay/lua/status` — live health, loaded script list, and reload count/status.
  - `POST /dev/roleplay/lua/reload` — force immediate hot-reload of `assets/roleplay/scripts/`.
  - `GET /dev/roleplay/lua/ui` — read merged live `UiPatchDocument` (`?surface=tv|phone|both`).
  - `POST /dev/roleplay/lua/ui/crud` — apply live `UiCrudRequest` overlay mutations (blocks,
    overrides, CSS vars, styles, selectors, `clear_all`).
  - `GET /dev/roleplay/lua/scripts` — list top-level `.lua` scripts in the root-jailed directory.
  - `GET|PUT|DELETE /dev/roleplay/lua/scripts/{name}` — read, atomically write, or delete a
    non-core `.lua` script (`director.lua` cannot be deleted); writes and deletes hot-reload
    immediately and **atomically roll back** on syntax or VM load errors.
  - `GET /dev/playground/toggles` — list built-in and custom toggles synced with live controls.
  - `POST /dev/playground/toggles/set` — flip a toggle (`{"key":"...","enabled":true}`) through the
    same live-wiring path as MCP.
  - `POST /dev/battle/view/{spawn,configure,transition,close}` — spawn, live-reconfigure,
    transition into, or close the 3D battle scene (backed by `df-battle`, default saved replay
    `74a03f36-1797360705498-8` on Slufter Meadow R41 10v10 warband) and attach/detach live phone
    controllers.
- **JSON-RPC 2.0 MCP tools (`POST /mcp`):**
  - **On `df-table`:**
    - Roleplay Lua CRUD & UI: `roleplay_lua_status`, `roleplay_lua_list`, `roleplay_lua_read`,
      `roleplay_lua_write`, `roleplay_lua_delete`, `roleplay_lua_reload`, `roleplay_lua_ui_crud`
      (same root-jailed atomic rollback guarantees as the HTTP routes).
    - 3D battle view orchestration: `battle_view_spawn`, `battle_view_configure`,
      `battle_view_transition`, `battle_view_close` (mirroring Lua `rp.battle_view.*`).
    - Runtime toggles CRUD: `toggle_list`, `toggle_get`, `toggle_create`, `toggle_update`,
      `toggle_delete`.
    - Structured log inspection: `logs_query` (filter by `subsystem`, `level`, `limit`).
  - **On `df-battle` (`assets/battle/scripts/control.lua`, `/dev/battle/config`, and `POST /mcp`):**
    - Battle Lua CRUD: `battle_lua_list`, `battle_lua_read`, `battle_lua_write`,
      `battle_lua_delete`.
    - Live battle runtime controls: `battle_state`, `battle_config_set`, `battle_control`,
      `battle_combatant_add`, `battle_combatant_remove`, `battle_player_control`, `battle_replays`
      to switch maps, presets, combatants, and replays without restarting `df-battle`.
- **Uniform structured audit logging:** Mutating Lua, MCP, and Toggle actions emit uniform
  `ROLEPLAY_LUA`, `MCP`, and `TOGGLE` log entries through the shared observability sink (queryable
  live via `logs_query`).
- **Playground Studio Toolbar (`/playground`, enabled under default `studio` feature):**
  - Razor-thin single-row inline obsidian-and-brass director bar with full URL query-param support
    and live URL sync (`?fixture=battle_scene|painters_day|ui_home`, `device=both|tv|phone|table`,
    `transition=cut|fade|wipe`, `zoom=model|pixels`, `aspect=16:9|off`, `res=720p|1080p`,
    `fps=24|30|60|off`, `status=...`, `pace=...`, `sound=...`, `music=...`, `tts=...`, `stt=...`).
  - `Stage` group: `Transition` (`Cut` / `Fade` / `Wipe`), `Zoom` (`Model` / `Pixels`), `16:9`
    aspect lock + `720p` (`1280×720`) / `1080p` (`1920×1080`) live render resolution (synced live
    to `#battlefield` via same-origin `df:res:` `postMessage` without reloading WebGPU), and `FPS`
    frame limiter (`24` / `30` / `60` / `Off`, synced live via `df:fps:`).
  - `3D Battle scene` (`battle_scene.json`): embeds `/battle` on the shared TV with shared
    responsive HUD rail rules (`battle-theme.css`) and automatically connects the live embedded
    phone (`df-battle-hand`) via ephemeral dev auto-seating (`"Battle Player"`), cleanly vacating
    ephemeral seats when swapping back to `ui_home` / `painters_day` while leaving real player
    seats intact.
  - `Runtime` group: `Reload Lua` button (`POST /dev/roleplay/lua/reload`), `Toggles` runtime
    drawer (`GET /dev/playground/toggles` + `POST /dev/playground/toggles/set`), and live status
    pill.

#### 4. Testing Matrix

| Scope | Command |
| --- | --- |
| Lua suites (roleplay + battle) | `cargo test -p df-roleplay-script` ; `cargo test -p df-battle-script lua_tests` |
| Fast focused native suite | `powershell -NoProfile -ExecutionPolicy Bypass -File development\scripts\fast-dev.ps1 -Task test-fast` |
| Native targeted tests (manual) | `cargo test -p df-campaign-wire` ; `cargo test -p df-playground --lib motion_style_tests` ; `cargo test -p df-playground --lib controls_tests` ; `cargo test -p df-playground --lib recipient` ; `cargo test -p df-table-host --lib mcp_tests` ; `cargo test -p df-table-host --lib lua_runtime_tests` |
| WASM check (default `studio` + browser crates) | `cargo check -p df-playground -p df-battlefield -p df-account-app --target wasm32-unknown-unknown` |
| WASM & host release-feature parity | `cargo check -p df-playground --no-default-features --target wasm32-unknown-unknown` ; `cargo check -p df-table-host --no-default-features` |
| Formatting (`rustfmt.toml`) | `cargo fmt --all -- --check` |
| Lint (`clippy`, warnings denied) | `cargo clippy -p df-table-host -p df-roleplay-script -p df-playground --all-targets -- -D warnings` ; `cargo clippy -p df-playground --target wasm32-unknown-unknown --all-targets -- -D warnings` |

### Mandatory SemVer, Pre-Commit Hook & Docker CI/CD

- **Single version source:** Root [Cargo.toml](Cargo.toml) (`[workspace.package] version`, baseline
  `0.1.0`) is the single source of truth for the product version.
- **Every feature and fix must bump SemVer:** Any commit changing shippable application code,
  assets, content, or container definitions (`crates/`, `assets/`, `content/`,
  `deploy/demo/Dockerfile*`, `deploy/demo/compose.yml`) MUST bump `[workspace.package] version`
  before committing:
  - Bug fixes / security fixes / compatible refinements: `bash development/scripts/version.sh bump patch`
  - New features / breaking 0.x changes: `bash development/scripts/version.sh bump minor`
  - Docs-only, planning-only, or CI/hook-only commits do not require a bump.
- **Pre-commit & CI enforcement:** Enable the repository hook once per clone with
  `git config core.hooksPath .githooks`. Both [.githooks/pre-commit](.githooks/pre-commit) and the
  `semver` job in [.github/workflows/ci.yml](.github/workflows/ci.yml) run
  [development/check-semver.py](development/check-semver.py) to block unbumped shippable commits.
- **Continuous GHCR Docker publishing & rollback:** Every push to `main` runs
  [.github/workflows/demo-release.yml](.github/workflows/demo-release.yml), which builds, verifies,
  and pushes `ghcr.io/dungeonfluxgame/dungeonflux-demo` and `dungeonflux-portal` tagged with
  `:<VERSION>`, `:v<VERSION>`, `:sha-<12hex>`, `:main`, and `:latest` plus a `release-manifest.json`
  artifact with immutable `@sha256:<digest>` pins. Roll back instantly via GitHub Actions
  [.github/workflows/rollback.yml](.github/workflows/rollback.yml) (`target_version: vX.Y.Z`) or on
  the host with `deploy/demo/deploy.sh <vX.Y.Z|--rollback>`.

### Mandatory End-of-Task Build Cache & Artifact Cleanup

Rust debug builds and test binaries (especially Windows `.pdb` symbols and `incremental/` caches)
can grow past `100 GB` and exhaust disk space (`os error 112`) or cause linker/memory failures.

- **Mid-run threshold:** Whenever free disk space on the workspace drive drops below `20 GB` during
  a long run, prune stale `.pdb`/`.exe` test binaries older than 30 minutes under
  `artifacts/build/*/debug/deps` (and `target/debug/deps`) plus `incremental/` directories older
  than 2 hours.
- **End-of-project / milestone cleanup (mandatory):** After final verification, commit, and push at
  the end of every project or multi-round goal (once no builds or subagents are running):
  1. Remove stale build caches (`artifacts/build/` and `target/`) and temporary scratch artifacts
     under `artifacts/tmp/` so the workspace does not retain tens of gigabytes of dead symbols.
  2. Verify free disk space (`Get-PSDrive C` on Windows / `df -h .` on Linux/macOS) before handing
     back to the user.
  3. **Never delete** `development/workflow.sqlite3` (or its `-wal`/`-shm` files) or any tracked
     source/asset files.
  4. Quick PowerShell prune (safe mid-run):
     ```powershell
     $c = (Get-Date).AddMinutes(-30); Get-ChildItem artifacts/build/*/debug/deps -File -EA SilentlyContinue | Where-Object { $_.Extension -in '.pdb','.exe' -and $_.LastWriteTime -lt $c } | Remove-Item -Force -EA SilentlyContinue
     $h = (Get-Date).AddHours(-2); Get-ChildItem artifacts/build/*/debug/incremental -Directory -EA SilentlyContinue | Where-Object { $_.LastWriteTime -lt $h } | Remove-Item -Recurse -Force -EA SilentlyContinue
     ```

### Mandatory Legal, IP, FinTech & Privacy Guardrails

All code, prompts, assets, pricing, payments, and public copy MUST obey the Florida LLC legal and
compliance constraints documented in
[planning/florida-llc-legal-and-business-plan.md](planning/florida-llc-legal-and-business-plan.md):

- **SRD 5.2.1 (CC-BY-4.0) & Zero WotC Product Identity:**
  - Rely exclusively on the System Reference Document 5.2.1 (`SRD 5.2.1`, Creative Commons Attribution
    4.0 International) and original content. Never include Wizards of the Coast Product Identity
    creatures, spells, settings, or non-SRD 2024 PHB/MM/DMG exclusives (e.g., Beholder, Mind Flayer
    / Illithid, Displacer Beast, Carrion Crawler, Githyanki, Umber Hulk, Yuan-ti, Forgotten Realms,
    Waterdeep, Baldur's Gate, Eberron, Ravenloft, Planescape, Strahd, Vecna, Mordenkainen, Tasha,
    Xanathar) in `df-content`, seed adventures, or AI prompts.
  - Preserve the exact verbatim SRD 5.2.1 CC-BY-4.0 attribution notice in public legal footers and
    in-app credits.
  - **Brand & Trademark hygiene:** Never embed `"dnd"` or `"d&d"` in new domains, trademarks, or
    product descriptors (`DUNGEONFLUX` is the brand; migrate legacy `dungeonfluxdnd.com` references
    before commercial launch). Do not use `"Dungeon Master"` in user-facing UI or marketing copy;
    use `"Storyteller"` or `"Game Master"`.
- **Closed-Loop Prepaid Compute Credits (FinCEN / Florida Ch. 560):**
  - Service credits are strictly closed-loop, non-transferable, and non-cashable (no P2P transfers,
    no cash-out wallets, no redemption outside DungeonFlux).
  - Enforce a hard per-account and session-pool credit balance ceiling strictly below `$2,000`
    (`<= $1,999`, default pilot cap `$500` / `500_000_000` micro-USD in `df-commerce` and
    `df-table-host`). Reject any top-up or contribution that would push a balance or pool over the
    configured cap.
  - Frame multi-player funding in user-facing and legal copy as a **Shared Session Compute
    Authorization** (not a "pot" or pooled cash wallet).
  - Purchased credits never expire (Fla. Stat. § 501.95 / § 717.1045); promotional credits may carry
    a clearly disclosed 30-day expiration and have zero cash value. Refunds follow a narrow 14-day
    untouched-pack window plus defect/shutdown remedies (never an on-demand cash-out wallet).
- **Payment Processors & Dev Safety:**
  - Launch live commercial billing **Stripe-only** (`DF_PAYPAL_LIVE=false`) until PayPal Compliance
    explicitly approves prepaid compute credits in writing.
  - Never enforce live Stripe/PayPal keys or block local play in `Profile::Development`.
- **AI Provider Commercial Licenses, Biometric Privacy (BIPA) & Content Safety:**
  - Never self-host non-commercial model weights (e.g., `FLUX.1 [dev]` requires a commercial license;
    use commercial APIs or Apache-2.0 weights such as `FLUX.1 [schnell]`).
  - Never use Free-tier Google AI Studio APIs for commercial traffic (use paid API / Vertex AI).
  - Pass `mip_opt_out=true` on Deepgram STT calls and enable Zero Data Retention (ZDR) on Groq.
  - **No voiceprints / Illinois BIPA:** Never extract, derive, or store biometric voiceprints or
    speaker-identification embeddings from player audio. Discard raw STT audio immediately after
    transcription unless explicit opt-in diagnostic consent is recorded.
  - **Content safety & jurisdiction:** Enforce an explicit NSFW / sexually explicit content ban in
    AI system prompts (Stripe AUP compliance) and restrict the commercial pilot to US 18+ adults.

Behavioral guidelines to reduce common LLM coding mistakes. Merge with project-specific instructions as needed.

**Tradeoff:** These guidelines bias toward caution over speed. For trivial tasks, use judgment.

## 1. Think Before Coding

**Don't assume. Don't hide confusion. Surface tradeoffs.**

Before implementing:
- State your assumptions explicitly. If uncertain, ask.
- If multiple interpretations exist, present them - don't pick silently.
- If a simpler approach exists, say so. Push back when warranted.
- Resolve routine implementation choices within the agreed design. For missing
  requirements or conflicting contracts, name the uncertainty and seek a decision
  while continuing work that does not depend on it.

**Read the code before you write it.** Before adding a type, function, constant, route, CLI
verb, error, module or file:
- Search the workspace for the thing you need (`rg` by concept, not just by your planned name).
  Read the owning module and its callers, the governing design document, and the style guide's
  "Interface shape" section.
- If it exists, use it. If something close exists, extend it in place. Never write a parallel
  copy (a second client, parser, reply shape, error enum, limit or helper). One concern has one
  surface.
- Never invent an API, field, crate, path, setting or behaviour the code and the design do not
  call for. If the task seems to need one, say so in the report and use the closest existing
  surface.
- Name things the way the surrounding code already names them, and match its existing patterns.
- Check [Built interfaces](planning/built-interfaces.md), the index of what exists, and keep it
  current in the same change (see "Document every interface" under Application architecture).
  Duplicated code and parallel interfaces are defects, even when they pass the tests.

## 2. Simplicity First

**Minimum code that solves the problem. Nothing speculative.**

- No features beyond what was asked.
- No abstractions for single-use code.
- No "flexibility" or "configurability" that wasn't requested.
- No error handling for impossible scenarios.
- If you write 200 lines and it could be 50, rewrite it.

Ask yourself: "Would a senior engineer say this is overcomplicated?" If yes, simplify.

## 3. Surgical Changes

**Touch only what you must. Clean up only your own mess.**

When editing existing code:
- Don't "improve" adjacent code, comments, or formatting.
- Don't refactor things that aren't broken.
- Match existing style, even if you'd do it differently.
- If you notice unrelated dead code, mention it - don't delete it.

When your changes create orphans:
- Remove imports/variables/functions that YOUR changes made unused.
- Don't remove pre-existing dead code unless asked.

The test: Every changed line should trace directly to the user's request.

## 4. Goal-Driven Execution

**Define success criteria. Loop until verified.**

Transform tasks into verifiable goals:
- "Add validation" → "Write tests for invalid inputs, then make them pass"
- "Fix the bug" → "Write a test that reproduces it, then make it pass"
- "Refactor X" → "Ensure tests pass before and after"

For multi-step tasks, state a brief plan:
```
1. [Step] → verify: [check]
2. [Step] → verify: [check]
3. [Step] → verify: [check]
```

Strong success criteria let you loop independently. Weak criteria ("make it work") require constant clarification.

---

**These guidelines are working if:** fewer unnecessary changes in diffs, fewer rewrites due to overcomplication, and clarifying questions come before implementation rather than after mistakes.

Source: [Karpathy-inspired guidelines](https://github.com/multica-ai/andrej-karpathy-skills/blob/main/CLAUDE.md) (MIT).

## Planning and project documentation

`planning/` contains the project's design documents. Agents MUST read and reference
the design documents relevant to their assigned task before implementation or
evaluation. Task briefs must identify those documents and the sections that govern
the work. Follow the approved design, and record missing requirements or conflicting
instructions in the devlog for the coordinator to resolve.

`docs/` contains the GitHub Pages project site: public project information, pages,
styles, and site assets. Keep design documents in `planning/` and development
strategies in `ADR/`.

`dungeonflux.old` is a read-only reference archive, not this project's spec. Honor
the requested work phase: planning and review do not authorize prototypes,
dependency installation, or importing old game files. Concept art guides visual
direction; it does not add gameplay requirements.

## Mandatory coding style

Every agent MUST read and follow [Coding style](planning/coding-style.md) and
[Rust style guide](planning/rust-style-guide.md) before implementing, repairing,
or evaluating code. The root `rustfmt.toml` governs formatting; agents must not
create their own style variants. Task briefs include these documents and the
applicable formatting, Clippy, target, and behavior checks.

Use explicit names, private crate internals, typed contracts/errors, deliberate
ownership, and bounded owned async work. Avoid speculative abstractions, silent
error/default handling, input-driven panics, and ad hoc logging. Preserve the
server-authoritative thin-client architecture and shared OTEL conventions.

Formatting and affected native/WASM lint/compile gates are required before approval.
Evaluators inspect both automated results and the
semantic style rules. Necessary exceptions are narrow, justified, and disclosed;
do not disable gates or reformat unrelated files. Code style cannot substitute
for the independent running-output evaluation required below.

## Application architecture

The new application is full-stack Rust, with a native backend and WebAssembly
browser clients. Do not add Go, JavaScript, or TypeScript application code.
Generated JavaScript glue for loading WebAssembly and browser API bindings is
allowed; application logic and UI source must remain Rust.
Exception (owner decision 2026-12-07): battle gameplay and battle rules are written in Lua on
CounterSplat's ECS, run on the server only (`df-battle-host`), with scene manifests and stat data as
data, so they reload without a Rust build. Rust keeps the ECS and Lua host, dice, grid queries,
routes and logs; browsers only draw. No Lua in the browser.

The server owns game state, rules, action validation, outcomes, and AI/media
orchestration. Browser clients stay thin: send input, render server-provided views,
and play server-provided audio. Do not duplicate game rules in clients or send
private game data for clients to hide. Read `planning/client-architecture.md`.
Read `planning/runtime-reliability.md` for authority, ownership, cancellation,
reconnect, stream, and persistence requirements extracted from the old devlog.

Never use string, keyword, word-list or whole-word matching to make a gameplay decision: what a
player or character meant, who a line addresses, which action or branch applies, whether text
reveals a secret. Those are Jev's (a model classification against a closed schema, with its
answer validated in code against ids and enums). String matching stays only for protocol, ids,
file formats and command-line grammar. Owner decision 2026-11-07; it supersedes any older
whole-word guard or word-table stand-in.

Keep the code swappable at its edges (owner decision 2026-11-29: "make sure the code is flexible
so we can swap other code, libraries and assets in"). Reach every external service (text, image,
voice, music and speech-to-text models, payments, identity, email, storage, hosting) through a
port the owning crate defines: a trait with a production adapter and a faithful fake, with the
provider chosen by config, never by a name hard-coded in logic. Keep a third-party library's
types inside the module that wraps it; public APIs between crates use our own types. The
exceptions are the shared vocabulary every crate uses on purpose: the async runtime's types (such as
`tokio::time::Instant` for deadlines and its channels) and the transport framework's composition
types at a transport boundary (an HTTP router or status code, a gRPC channel, body or status). Find assets
and content (pictures, voices, music, fonts, styles, adventure packs, catalogs) by id through a
manifest, pack or config entry, never a path written in code. Model instructions are the one
deliberate exception: they are specifications reviewed as code, kept in named `const`s. Game logic itself stays
concrete: no trait without two real implementations. Details: "Swappable boundaries" in
`planning/coding-style.md`.

Document every interface other code is meant to build on as you create it (owner decision
2026-11-29), so later code finds and reuses it: its contract goes where it is defined, and it is
listed in `planning/built-interfaces.md`. That file's rules are the single procedure (what gets an
entry, where the contract lives, removal, renames and moves).

Each subsystem is a separate Rust crate with a small public interface and private
implementation. Read `planning/subsystem-architecture.md`,
`planning/subsystem-interfaces.md`, and `planning/feature-inventory.md` for the
concrete crate map, planned contracts, and legacy feature coverage. Read
`planning/runtime-directors.md`, `planning/narrative-engine.md`,
`planning/interaction-engine.md`, `planning/tempo-engine.md` and
`planning/asset-engine.md` for the separate
story, NPC/world, knowledge, intent, encounter/combat, experience and tempo
subsystems. All propose pure staged changes through the engine/session owner;
rules retain mechanical authority and clients only render audience-safe plans.
Follow
`planning/implementation-roadmap.md` for prerequisites and delivery order. Freeze
concrete shared types and resolve applicable open gates before dispatching dependent
implementation. Preserve contracts when refining a crate and coordinate consumers.
Read `planning/gap-analysis.md` and the applicable campaign-authoring,
long-horizon-state, rules-effect-model and expansion-boundaries documents for
source-backed import/memory/effect contracts and conditional platform scope.
Summaries and semantic indexes never replace canonical truth; imported content
never becomes executable rules. Required standard progression/inventory stay on
the core campaign backlog. Hosted remote/mixed-room play is required core;
read planning/feature-refinement.md and remote-play.md. Read campaign-cinematics.md
for observer-safe recaps/trailers/critical cues and generated-content.md for
standard-compatible templates plus explicitly disclosed versioned custom opt-in.
Never let provider failure withhold required rewards, or let cosmetic cinema
change source outcomes/timing. Do not dispatch unselected async/community work.

Standard 2024 fifth-edition D&D rules support is required. Read
`planning/rules-support.md` and `planning/rules-coverage.md`; coverage families are
planned, while exact book/catalog/source revisions remain an implementation gate.
Do not silently substitute custom rules, demo shortcuts, or mixed editions.

Observability is required from the first implementation. Read
`planning/observability.md` and include the relevant telemetry and diagnostic
requirements in subsystem plans, task acceptance criteria, and evaluations.

Use OpenTelemetry for structured logs/traces with a dedicated SQLite telemetry
database and read-only agent review access. Capture all emitted logs at enabled
levels without log sampling, propagate correlation through asynchronous work,
and make ingestion lag/loss visible. Use the shared instrumentation path, durable
spooling, bounded export, and tested recovery; do not create competing ad hoc
logging paths except the planned emergency startup/exporter-failure diagnostics.

PostgreSQL is the required backend database for durable gameplay state. The
development queue/devlog stays SQLite and is separate from telemetry storage.
Read `planning/storage-architecture.md` before persistence or telemetry work.
Agents must not mutate telemetry or treat runtime logs as authoritative game data.

Client/server game communication uses generated Rust RPC contracts through the
planned native gRPC-over-WebSocket bridge port. Read `planning/rpc-transport.md`.
Preserve all four RPC modes and transport semantics; verify the browser/WASM
feasibility gate before dependent implementation. Read `planning/rpc-api.md` for
the planned service/message shape, authorization, durability and stream semantics.
Concrete protobuf numbering/generation is a shared-owner prerequisite. Do not
silently replace this with a custom RPC envelope or assume a
native Tonic channel works in a browser without checking its runtime requirements.

After initial integration, every subsystem crate must undergo the optimization
pass in `planning/optimization.md`. Use representative baselines, profiles, and
measured targets; preserve correctness and contracts, verify integrated results,
and track remaining performance gaps. Avoid speculative optimization before this
gate or rewrites without measurable benefit.

## Development strategies

Read applicable decisions in `ADR/` before implementation or evaluation:

The source-backed project plans live in `development/workflow.sqlite3`; read
[Plan database](planning/plan-database.md) and its manifest/query index. Complete
plan coverage does not make every blueprint a dispatchable atomic task. Resolve
applicable gates and preserve a bounded execution brief before claiming work.
Keep this durable database and its WAL/SHM outside artifact cleanup; coordinator
authority and independent evidence-based completion still apply.
Read [Development quality](planning/development-quality.md) for the installed
quality skill, separate review cache and minute heartbeat. Only the coordinator
uses its idempotent findings-intake command; quality review never approves work.
Commercial cost/budget work follows [Pricing and costs](planning/pricing-and-costs.md):
dated rates are research inputs, not pinned provider availability or profitable
capacity promises; selected bounds and payment/usage models require verified gates.

- [ADR 0001](ADR/0001-sqlite-agent-workflow.md): SQLite task queue, worker/evaluator
  separation, and verified completion.
- [ADR 0002](ADR/0002-resource-scheduling-and-cleanup.md): run as many useful agents
  as memory and other limits permit, reserve build/review capacity, and dispatch
  a lightweight stale-artifact cleanup worker every 30 minutes during active runs.
- [ADR 0003](ADR/0003-agent-devlog.md): subagents append development observations
  to SQLite for later process refinement.
- [ADR 0004](ADR/0004-development-reliability.md): concrete task briefs,
  integration ownership, meaningful verification, and build-specific handoffs.
- [ADR 0005](ADR/0005-frontier-output-evaluation.md): coordinator-spawned frontier
  evaluators with computer use and vision, independent running-output checks,
  and evidence-based approval.

## Implementation and evaluation

- Use a frontier coordinator; prefer Luna/Muse for ordinary bounded work, sparing
  Terra/Sol for harder logic/interfaces, and Sonnet 5.5+ for UI with Opus sparingly.
  These are routing preferences subject to actual model/tool availability, not
  assumed capabilities. Follow ADR 0001 and record necessary substitutions.
- Delegate each user work message or scoped atomic work-item message to one
  implementing subagent owning the whole result. Do not split that single item
  among multiple parallel implementation agents or create recursive delegation
  of the same item. Separate independently scoped messages may use different
  workers when prerequisites, edit areas and resource limits permit. The
  independent frontier evaluator remains a separate completion gate; this rule
  does not remove output evaluation or authorize duplicate implementation.
- The coordinator spawns an independent frontier evaluator for each submission,
  with computer use and vision actually enabled. Follow ADR 0005: operate and
  visually inspect running user-facing results, execute affected boundaries for
  internal tasks, and perform integrated feature acceptance. Code review alone
  cannot approve work. Map every required criterion to current observed evidence;
  missing capabilities or unperformed checks keep review pending. Audio needs an
  appropriate playback observation; vision alone cannot verify it.
- A feature gets at most 10 adversarial evaluator (Sol) rounds (owner decision 2026-11-30). The
  11th round is a final pass by an Opus agent: it reads the last verdict, fixes what is genuinely
  needed, runs the checks and gives its own verdict; on its PASS the coordinator commits and
  pushes. A feature already past 10 rounds goes straight to that final pass.
- After two unsuccessful implementation/repair attempts on the same task by
  Luna-, Terra-, or Muse-class workers, the coordinator spawns Sol for logic,
  interfaces, or computer-use work; Sol or Opus for UI/UX/gameplay experience.
  The initial attempt counts. Switching economical workers does not reset the
  count. Carry forward defects, tried approaches, evidence, and devlog references
  under ADR 0001; fix unavailable prerequisites rather than replaying blocked
  attempts. The escalated worker still needs independent frontier evaluation.
- Work from one bounded task/attempt. The brief identifies why, governing design,
  source revision, owning crate, permitted paths, acceptance/failure cases,
  integration hooks and their owners, verification, and relevant known pitfalls.
  Preserve that brief for the attempt. Report missing prerequisites precisely;
  do not invent public contracts or silently substitute production stubs.
- Never use git worktrees (or the Agent tool's `isolation: "worktree"`). All agents
  work in the one shared checkout. Give each agent its own files, and include shared
  schemas, composition files, manifests, and layout foundations in edit-area conflicts
  so two agents never edit the same path. Do not clobber each other: before editing,
  re-read the file as it is now and change only your task's paths with exact edits;
  never reset, checkout, stash, or rewrite files you do not own; keep your files
  compiling at every save, since a broken file stops everyone's build. A compile error
  in a file you do not own is its owner's to fix: wait and retry, do not edit it.
  The coordinator integrates sequentially and owns authoritative task state.
- Make connecting work explicit. Registered executors, reachable callers,
  complete projections, mounted views, and real asset bytes are part of an
  integrated feature. A tested helper alone does not prove the feature works.
- Use focused checks plus verification at the affected boundary. Timing and
  concurrency checks use controlled clocks and synchronization. Ordinary provider
  checks use faithful fakes/local fixtures; live calls require a scoped task with
  deadlines and spend limits. Do not weaken an assertion without verifying the
  approved behavior changed.
- Scene and interaction timing is part of correctness. Play and judge it as a person at the
  table would, at human pace: a line must stay up long enough to read across a room and must
  not be cut off by its voice or the next line; backgrounds and figures must not flicker,
  swap or vanish while a scene lasts; nothing may change faster than a person can follow.
  Measure it from the logs (when each line, plate, clip, figure and scene change starts and
  ends, and why). If a timing you need is not in the logs, add it to the logs through the
  shared instrumentation path as part of your task, and report the measured values.
- Browser changes need browser-target checks and a real browser smoke test.
  Verify same-phase updates, reconnect, asset failure, and audio playback when
  relevant. CLI success, coverage totals, and critic scores are not substitutes
  for the user behavior being evaluated.
- Identify the commit, build, configuration, and relevant asset revision tested.
  Do not test stale binaries or silently build another revision. Use your own
  preview port/data directory and owned processes. Keep builds fixed during
  playtests and performance measurements; preserve the last verified preview.
- Handoff includes task/attempt, commit, changed paths, delivered behavior,
  integration status, check commands/results, retained evidence, known gaps,
  distinct follow-up proposals, and devlog IDs. State unperformed checks plainly.
  Evaluation verifies the submission; integration checks verify the resulting
  source before the coordinator marks the task done.
- Track workers and child processes, bound searches to relevant project paths,
  and stop only processes you own. A process exit without a submission and
  handoff is not a completed task.

## Agent devlog

Every spawned worker, evaluator, and cleanup agent records meaningful confusion,
conflicting instructions, errors, defects, blockers, challenges, and discoveries
through the SQLite devlog write command when available. Link entries to the task
and attempt; state what happened, what you tried, and the observed outcome.
Append linked resolutions or corrections instead of rewriting earlier entries.
Record significant unresolved issues before handoff. Keep entries concise,
separate facts from hypotheses, and exclude secrets and routine progress noise.
Devlog writes never mark work complete or change queue state.
The planning-phase append command is `development/devlog.py --context <json>
--entry <json>`. The coordinator supplies the execution-context file; the entry
contains the observation, with optional retained evidence/link. Same-ID retries
are idempotent and changed observations use new linked rows. This local role
contract does not replace the future runner's trusted identity/access binding.

## Workspace hygiene

Leave the repository as you found it plus your task's change, and nothing else. Before handoff,
run `py -3 development/hygiene-check.py` and fix what it reports. `RESULT PASS` is required, or
name each remaining item and why it stays.

- **Files.** Scratch files, logs and evidence go in `artifacts/tmp/<task-or-attempt-id>/`. Never
  put them in the top level of `artifacts/tmp/`, the repository root, a crate or the system temp.
  Delete them at handoff unless the handoff lists them as retained evidence. All of `artifacts/`
  is gitignored, so nothing durable may depend on it (ADR 0002, ADR 0003).
- **Builds.** Each lane reuses one warm `artifacts/build/<lane>` directory. Never make a fresh
  target directory per attempt, review or fix: a cold host build costs minutes. Never delete a
  build directory another agent or a running process uses. Build output, caches and tool settings
  stay under `artifacts/`.
- **Edits.** Change files with exact edits. Never rewrite a whole file you did not create. Keep LF
  line endings and the file's encoding; a Python or shell write on Windows must set `newline="
"`.
  Run a formatter only on files you changed. Move or rename files only when the task is that move.
- **No leftovers.** At handoff there are no temporary tests or debug output, no commented-out
  code, and no `#[allow]` "for later". There are no shims, aliases or transitional variants either,
  unless the same task removes them. A migration finishes its own migration.
- **Scope.** Touch only the paths the brief gives you. Add no new docs, READMEs, crates, modules or
  abstractions unless the task needs them. Make no drive-by refactors. List anything else you notice
  in the handoff.
- **Processes.** Track every process you start (hosts, watchers, browsers, dev servers) and use
  your own port. Stop them before handoff. Never stop a process you did not start.
- **Git.** Only the coordinator stages, commits, stashes, resets, checks out or pushes. Never leave
  conflict markers. Before handoff, check `git status` and `git diff --stat`: every changed path
  must trace to the task.
- **Reports.** Keep them short: what changed, commands and results, gaps. Put long logs in your
  `artifacts/tmp/<id>/` folder and give the path; never paste them.
- **Gameplay refinement mode.** When the owner asks for speed over depth, make small direct edits
  with one warm build and one browser check. Mark every test still owed with
  `TODO(DEV-12): <test>` (tracked in `planning/issue-triage.md`).

## Changelog

The coordinator maintains `CHANGELOG.md` in six-hour work blocks. Capture every
integrated commit with its hash and subject, plus the block's timestamps and Git
revision range. Close a shorter final block when a work session ends. Use
integration order and revision ranges so no commit is missed or counted twice.

## Hosted-service authority

Read planning/commerce-service.md, service-operations.md and commercial-validation.md
before account/payment/provider admission, deployment/security/lifecycle or commercial
work. Pure df-commerce policy and native facade are distinct; existing auth and
provider ports delegate to one tenant/entitlement/ledger authority. Current grants,
hierarchical liability and dispatch uncertainty are enforced at durable admission
and native egress; never release Unknown spend because a lease expired. Respect
redaction/backup tombstones and reviewed RightsGrant. Canonical speech slots and
listener-safe context cannot be replaced by a model critic's assurance. Design
scores, planning PASS and assumed cash scenarios are not runtime/customer evidence.

## Visual development journey

The coordinator maintains one screenshot recorder during active development.
Read [Screenshot journey](development/screenshot-journey.md), register only the
current passive public/synthetic DungeonFlux preview, and start/renew its bounded
active lease when actual work starts or continues. Stop it when the development
run ends. Scheduled minute ticks must never renew activity; agents must not start
competing timers. Report preview/source/task changes so the coordinator can update
its registration. A local game preview exists via `development/run-gameplay.sh`;
earlier static-site captures remain a project-site baseline.

Retain an actual browser screenshot and timestamp/source/task metadata each active
minute, even when unchanged. The recorder appends scoped devlog entries; routine
photo evidence is explicitly requested and does not imply approval or game progress.
Never capture the user's desktop, unrelated tabs, credentials, private player views
or a page that auto-joins, purchases or invokes providers. Missing/late captures
remain explicit outcomes. Protect `development/evidence/journey/` from cleanup;
the disk cap stops capture instead of deleting history. Browser profiles/staging
belong in `artifacts/tmp/journey/`; captures use an isolated owned headless browser.
