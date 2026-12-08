# Battle integration: mounting the battle in the table

Owner request, 2026-12-08: "Make sure the code is well optimized and easy to reintegrate back into
the main engine."

The battle runs today as its own development server, `df-battle` (crate `df-battle-host`, port
7890; `development/battle.sh`). This file says how the table host (`df-table-host`) will mount it:
what it calls, which routes it serves, how the TV and the phones reach the pages, what stays
development-only, which concepts both hosts have twice and how they merge, and the order of work.
The battle rules stay in Lua on the server (`planning/battle-lua.md`); the pages only draw.

## The public surface (built, `df-battle-host`)

The crate docs (`crates/df-battle-host/src/lib.rs`) name it; rustdoc holds each contract and
`planning/built-interfaces.md` lists it.

Pace: the paced tick (`BattleSettings.tick`) waits for the TV's dice moments. After a tick, the arena holds the next one for the sum of the new rolls' `moment_ms` (initiative left to the opening's hold), logged as `BATTLE dice hold rolls=N ms=M` and `BATTLE dice hold resumed`; dev steps and a phone hero's wait are unaffected.

| Item | What the table does with it |
|---|---|
| `routes::BattleHost::new(catalog, settings, package_directory, party, seats)` | Builds the host once at start: the level catalog, `BattleSettings` (assets folder, dice seed, pace, replays folder), the page package folder, the default party (empty for the table), and its `HeroSeats`. |
| `BattleSettings::preset` (`df-battle serve --preset NAME`) | The encounter preset new battles use: written to `battle.config.preset`, read by `scripts/encounter.lua`; an unknown name is refused at start with the script's preset names. Also kept in the replay header. `None` keeps the script's default. |
| `BattleHost::start(level, party)` | Starts the battle on a level with the table's hero sheets (the schema the table host already writes; each sheet's `id` is the battle's combatant id). Replaces a battle already running there. `BattleHostError::{UnknownLevel, Battle}`. |
| `BattleHost::outcome(level)` | `None` while the battle runs, then `BattleOutcome { winner, reason, round }`. |
| `BattleHost::events(level, after_seq)` | The feed events after a sequence number (the newest 64 the runtime keeps; the replay file holds them all): what the table narrates or records. |
| `BattleHost::stop(level)` | Stops the battle; its replay stays on disk. Audit line `BATTLE battle stopped level=`. |
| `routes::play_router(host)` | Every route a table serves: the battlefield page and package, the levels, the battle state and inspect views, the VFX files and timing log, the timeline view, and the phone page with its view, claim, release and act. |
| `hand::seats::HeroSeats` | The port where the table binds a phone to its hero (below). |

`routes::dev_router` (reset, step, pause, seek, resume, the replay list and load),
`hand::seats::OpenSeats` (any phone plays any hero) and `serve::dev_server_router` (both routers)
are the development host's own; the table mounts none of them. The `df-battle` binary is the thin
shell: `main.rs` parses options (`options.rs`) and `serve::run_serve` builds a `BattleHost` with
`OpenSeats` and serves `dev_server_router`.

The public items take our own types, plus two deliberate exceptions, both named in their docs:
the hero sheets and feed payloads are the scripts' JSON (`serde_json::Value`, as in
`BattleSnapshot`), and `HeroSeats::check` reads the request's `HeaderMap` and the routers are axum
`Router`s, the transport framework's types at a transport boundary (AGENTS.md, "Keep the code
swappable at its edges"). CounterSplat and mlua types stay inside the battle crates.

## Seat binding

Every phone request that names a hero (its view with `?hero=`, claim, release and act) asks
`HeroSeats::check(headers, level, hero)` before the battle is touched. A refusal is answered as a
`HandReply::Rejected` with `HandError::NotYourHero` (HTTP 403) or `UnknownHero`, and logged as
`BATTLE hand refused ... error=not_your_hero`. The hero list (`/battle/hand/{level}` without a
hero) is not checked: it names no hero.

The table implements it over its seat book, in `df-table-host` (one small type, no new concept):
`SeatCaller::of(state, headers)` reads the seat key (or, on loopback, `x-df-dev-seat`); the seat's
hero sheet `id` must equal `hero`. A table does not need claims beyond that: the claim still says
"my phone plays my hero now", and the seat check says whose hero it is.

## Routes and prefixes

All battle routes are `df_battlefield::wire::path`, `df_battlefield::timeline::path` and
`df_battle_hand::wire::path`. The play routes are under `/battle/` except three page addresses:

| Today | Served by | After step 1 |
|---|---|---|
| `GET /` (battlefield page) | `play_router` | `GET /battle/` |
| `GET /pkg/{file}` (both pages' glue, wasm and css) | `play_router` | `GET /battle/pkg/{file}` |
| `GET /hand` (phone page) | `play_router` | `GET /battle/hand` |
| `/battle/...` | `play_router` | unchanged |
| `/dev/battle/...` | `dev_router` | unchanged |

The pages fetch absolute addresses (the wire `*_address` functions, `fetch.rs` in each page and the
static `index.html`, `hand.html`), so the table merges `play_router` at its root rather than nesting
it under another prefix; step 1 makes the whole battle surface live under `/battle/`, so the merge
cannot collide with the table's own `/`. The table serves no `/battle`, `/hand` or `/pkg` path
today. Step 1 is not done yet: it changes the development URLs everyone uses on 7890.

## How the TV and phones reach the pages

- **TV.** When the table starts a battle it tells the display to show the battlefield page for that
  level, `/battle/?level=<id>` after step 1 (today `/?level=<id>`), in place of the scene plate. The
  page polls `/battle/state/{level}` and draws; nothing else changes on the TV. Its replay bar
  calls dev routes, which the table does not serve, so the table build hides it (part of step 2).
- **Phones.** Each seat page gets a link (or a tab) to `/battle/hand?level=<id>&hero=<its hero id>`
  while a battle runs. The phone page does not send a seat key yet: its one request function
  (`crates/df-battle-hand/src/fetch.rs`, `send`) adds the key the seat pages send (part of step 2),
  and `HeroSeats` checks it.
- **End.** The table polls `outcome(level)` (or reads `events`) and, on an outcome, stops the
  battle, returns the TV to its scene and records the result in the session.

## Duplicated concepts and their merge steps

| Concept | Battle host | Table | Merge step |
|---|---|---|---|
| File serving | `routes::{send_file, read_bounded, content_type}` (bounded read, no-cache for pages) | `playground/files.rs::{content_type, read_file}`, `media_library::entity_tag` (304s) | Move the table's file reply (type, bounded read, entity tag and 304) to a shared crate both hosts use (or expose it from the table crate the battle host depends on), then delete the battle copy. Adds 304s to the battle pages for free. |
| Dice | `df-battle-script` `SeededDice` and `host.request_draw` (seeded, recorded per tick for replay) | `df_table::ports::Dice` with `adapters/dice.rs::{SeededEntropy, DrawRecord, ReplayDice}` | Give `BattleConfig` a dice source behind the table's `Dice` port (its seeded adapter in play, `ReplayDice` for replay), keeping the battle's per-tick draw record as the replay's input. Needs the port to answer a whole roll request (`faces`, `count`) the way `request_draw` does. |
| Party sheets | `party::read_party` (a file or a folder of `sheet-*.json`) | the table writes the sheets and holds them in memory | The table calls `BattleHost::start(level, sheets)` with its sheets directly; `read_party` and `--party` stay for the development host only. |
| Wire envelope | `HandReply::{Done, Rejected}` with the closed `HandError` keys; `DevReply` | `SeatReply` and `dev_http::reply` | Keep the battle's replies (their keys are the phone page's contract) and map them to the table's envelope at the seat page if the table wants one envelope; no change before the phone page moves into the seat pages. |
| Logging | `df_observe::record_audit_line("BATTLE", ...)` | the same shared path | Already shared. The `df-battle` binary installs its own print sink; under the table the table's sink receives the same lines. |
| Options and environment | `options.rs` (`DF_BATTLE_*`) | the table's config | Development host only; the table passes `BattleSettings` from its own config. |
| Levels | `catalog::LevelCatalog` over a CounterSplat level folder | none | No duplicate. The table names the level folder in its config. |
| Dollar amounts | `finisher::settings::parse_micro_dollars` (the finisher's spend cap and per-second price: digits, at most six decimals, no `$`) | `df-table-host` `audio_cost::parse_usd_to_micro_dollars` (allows `$`, drops decimals past six); `df-account-app` `money::parse_dollars` (cents) | Move one micro-dollar parser to a crate both hosts use (beside `df-commerce`'s micro-dollar amounts), refusing a seventh decimal rather than dropping it, then delete the finisher's copy. The battle host must not depend on `df-table-host`. |

### Known duplicates: tempo and music

The battle's music (`crates/df-battle-host/src/tempo.rs`, `tempo/*`; table
`assets/battle/audio/music.json`) runs on `df-tempo`, which now holds the reusable pieces:
`df_tempo::run::TempoRun` (one live tempo over `advance_presentation`, with the recent impulses a
cue reads) and `df_tempo::cue` (`CueCondition`, `CueMoment`, `CueRules`, `Momentum`, `wanted`,
`decide`: first matching profile wins, hold margin, minimum dwell, an unready cue is skipped).
The table host's journey tempo still has its own copies; they were not moved in this pass because
`tempo/routes.rs` and `music/*` carry another agent's uncommitted edits and the battle host must not
depend on `df-table-host` (the table will depend on the battle host).

| Concept | Battle host | Table | Merge step |
|---|---|---|---|
| Tempo run | `df_tempo::run::TempoRun` | `df-table-host` `tempo/run.rs::TempoRun` | Make `tempo/run.rs` a thin wrapper of `df_tempo::run::TempoRun` (its `impulse(rule, strength, note, now)` scales the push and calls `TempoRun::impulse(kind, push, release, rule.target_permille, now)`; the note stays in the wrapper); `Moment` becomes `df_tempo::cue::CueMoment` plus the target and fatigue it reports. |
| Cue choice | `df_tempo::cue::{wanted, decide}` | `tempo/cue.rs::{wanted, decide}` | Replace both functions' bodies with calls to `df_tempo::cue` over `MusicTable::conditions()` (convert `table::Condition` to `CueCondition`, `PhaseKey` to `TempoPhase`), map `CueChoice`/`CueReason` onto `Choice`/`DecisionReason`; keep `cue_tests.rs` green unchanged. |
| Phase and momentum keys | `df_battlefield::wire::MusicPhase`, `tempo/table.rs::MomentumKey` | `tempo/request.rs::{PhaseKey, Momentum}` | Once the table host's tempo views move to the wire, use one key enum for both (same serde names). |
| Composer port | `tempo/compose.rs::{Composer, ElevenLabsComposer}` with the 30-minute ledger | `music/backend.rs::{Composer, ElevenLabsComposer}` with the library cache and `PAUSE_MUSIC_CREATION_DEFAULT` | Move the port and the ledger to one crate both hosts use (a `df-media` music module or `df-providers`), keeping both budgets: the battle's persisted one-per-30-minutes ledger and the table's pause switch. |
| Music table | `assets/battle/audio/music.json` (`policy`, `impulses`, `when` as the market tables; tracks by id instead of prompts) | `development/market-threads/*.music.json` | Keep both files; the shared parts already read alike. A merged reader lives with the moved run and cue. |

When the table mounts the battle it gets the music with `play_router` (the battle view's `music`
field and `GET /battle/music/{track}`); it installs its own composer with
`tempo::compose::install` (or none, and the battle only reuses its tracks).

## Order of work

1. Battle owner: move the three page addresses under `/battle/` (the wire `path` constants, the
   static pages' `href` and `import`, `development/battle.sh` usage) and update the dev URLs.
2. Table owner: build one `BattleHost` at start with the table's `HeroSeats` (over `SeatCaller`) and
   merge `play_router(host)` into the player listener; the battle owner makes the phone page send
   the seat key and hides the battlefield's replay bar when the dev routes are absent. Verify: the battlefield page and a seat's
   phone page load through the table, and a phone with another seat's key gets `not_your_hero`.
3. Table owner: a "battle" step in the session flow: `start(level, sheets)` from the scene's battle
   map and the seated heroes, the TV switch to the battlefield page, the seat page's hand link, and
   on `outcome` the stop and the return to the scene.
4. Both owners: merge file serving into one shared reply (above), then the dice port.
5. Battle owner: narrow the crate's module visibility (today every module is `pub`) to the surface
   listed above once the table compiles against it.

## Measurements (2026-12-08, optimization pass)

Per `planning/optimization.md`. Debug host build (the one `battle.sh` serves), The Barn
(`58d333ae`, 12 by 9 voxel grid), the seven heroes of a saved replay, seed 1; 48 ticks and 15 turns,
identical before and after. Bench: `crates/df-battle-host/examples/battle_bench.rs`.

| Measure | Before | After |
|---|---|---|
| Tick, no turn start (mean / p50 / p95) | 53.5 / 47.0 / 85.1 ms | 12.8 / 12.7 / 19.1 ms |
| Tick, turn start (mean) | 59.4 ms | 16.3 ms |
| Empty runtime command (a resource read) | 1.39 ms | 0.04 ms |
| Snapshot | 1.66 ms | 0.46 ms |
| Script revision (per checkpoint) | 20.9 ms | 0.9 ms |
| Church (`34eb266d`, 40 by 40), tick mean / max | 59.0 / 1038.7 ms | 30.8 / 245.2 ms (22.7 / 179.4 on a quieter machine) |
| TV state poll over HTTP, paused (p50 / p95, bytes) | 4.46 / 5.96 ms, 6,421 B | 2.50 / 3.68 ms, 6,441 B |
| Phone view poll over HTTP (p50 / p95, bytes) | 4.46 / 6.63 ms, 1,734 B | 1.73 / 2.56 ms, 1,749 B |
| Battlefield module (raw / gzip) | 2,929,783 / 838,928 B | 2,390,264 / 717,811 B |
| Phone module (raw / gzip) | 543,035 / 154,934 B | 471,928 / 147,454 B |

What changed: the Lua interpreter and ECS crates and the voxel crate build at `opt-level = 3` in dev
(root `Cargo.toml`); the runtime looks for saved scripts only before commands that run or restore
the battle (and at least every reload poll), not before every read; the scripts' revision hash is
kept until a file changes; `host.grid.cover3d` and `sight3d` answers are remembered per grid
(`MAXIMUM_REMEMBERED_SIGHT_LINES`) and `cover3d` stops tracing once a line can no longer be the
least blocked; `rules/grid.lua` `search` remembers each square's extra cost and multiplier for one
search; the pages build with the `battle-wasm` profile (release, LTO, one codegen unit). The
checkpoint (104 KB per turn) and the BattleView JSON (about 6 KB per poll) were measured and left:
the polls already cost well under the 1.2 s pace. A revision or ETag on the state poll was measured
and declined for now: the server answer is about 2.5 ms, the phone page already skips an unchanged view and the
battlefield applies a view incrementally.
Frame time of the battlefield page was not measured (the review browser ran the page hidden, at one
frame a second); the HUD rewrites figure plate positions every frame, the first place to look.
