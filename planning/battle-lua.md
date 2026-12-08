# Battle in Lua: the shared contract

Owner decisions, 2026-12-07:

- Use CounterSplat's splat renderer and its ECS with Lua scripting for battles.
- All battle gameplay and all battle rules are Lua, for iteration speed. Lua runs on the server
  only. The browser only draws.
- Scripts reload live.
- The battle runs as its own dev server, `df-battle`, on port 7890. It is separate from the TV
  display on 7878/7879.

This file is the contract between the four agents building it. Change it only through the
coordinator. If a part of it does not work, say so in your handoff with the change you need.

## Who owns what

| Agent | Owns (only these paths) | Delivers |
|---|---|---|
| A, renderer and server | `vendor/countersplat/crates/{assets,shaders,render}`, `crates/df-battlefield/`, `crates/df-battle-host/` (all of it), `development/battle.sh` | `df-battle serve` on 7890. It serves the page, the level files and the catalog, and maps the runtime's snapshot to `BattleView` (`crates/df-battlefield/src/wire.rs`). It wires `df-battle-script` in, in place of the `df-rules` staging in `battle.rs`. |
| B, Lua runtime | `vendor/countersplat/crates/{ecs,scene,scene-ecs,scripting-lua}`, `crates/df-battle-script/` (new library crate) | The ECS world, the Lua host, the `host` API below, live reload, the Lua test runner, and the snapshot export. |
| C, rules | `assets/battle/rules/` (including `rules/tests/`), `assets/battle/data/` | The 2024 SRD 5.2.1 combat rules in Lua, the stat data, and Lua tests. |
| D, gameplay | `assets/battle/scripts/`, `assets/battle/scenes/` | Encounter setup, the turn loop, enemy and hero tactics, and the battle scene manifest. |

Root `Cargo.toml` and `Cargo.lock`: A and B may each add their own members and dependencies with
exact edits. Re-read the file before editing it. Nobody edits `crates/df-table-host/`,
`crates/df-playground/`, `crates/df-combat/`, `crates/df-rules/`, existing `development/` files or
other `assets/` folders. Another agent's playtest is live on 7878/7879.

Build dirs:

- A uses `artifacts/build/battle`.
- B uses `artifacts/build/battle-script`.
- C and D need no Rust build of their own. They run Lua tests through B's runner, with
  `CARGO_TARGET_DIR=artifacts/build/battle-script`.

Only A runs `df-battle`, on 7890 only. Nobody runs git.

## Files and reload

```text
assets/battle/
  rules/        C: Lua modules, one concern each (init.lua, initiative.lua, movement.lua,
                attack.lua, damage.lua, death.lua, conditions.lua, reactions.lua, actions.lua, ...)
  rules/tests/  C: *_test.lua, run by B's runner
  data/         C: monsters.lua, weapons.lua, heroes.lua (classes and levels), conditions.lua
  scripts/      D: encounter.lua, turns.lua, tactics.lua
  scenes/       D: <scene-id>.json (CounterSplat scene format: level id, camera, grid placement, props)
```

The runtime watches all four folders. When a file is saved:

- The changed module is reloaded. The ECS world, which holds all battle state, is kept.
- A module that fails to load is refused, and the last good version keeps running.
- The error and its line go to the log and into the snapshot (`reload.error`).
- A successful reload adds one to `reload.count`.
- Modules are loaded through `require`. On reload the runtime clears the changed module from
  `package.loaded` and the modules that required it.
- Modules keep no battle state in Lua locals. State lives in ECS components and resources, so it
  survives a reload.

## The `host` API (B provides it; C and D use it)

| Call | What it does |
|---|---|
| `host.roll(count, sides)` | Returns a table of faces. Seeded: the same seed gives the same fight. |
| `host.request_draw(kind, who, spec)` | A die the player rolls themselves (later, from the phone). Returns a pending id. The dev server answers it at once from the seeded dice. |
| `host.grid.size()` | Returns `cols, rows`. |
| `host.grid.open(col, row)` | Returns a bool. |
| `host.grid.cover(from_col, from_row, to_col, to_row)` | Returns `"none" \| "half" \| "three_quarters" \| "total"`. |
| `host.grid.line_of_sight(from_col, from_row, to_col, to_row)` | Returns a bool. |
| `host.log(kind, fields_table)` | Writes a `BATTLE <kind> k=v ...` line through the host's log. |
| `host.event(name, payload)` | Adds an event to the battle feed in the snapshot: an attack, damage, a move, a death save, and so on. |
| `ecs.*` | CounterSplat's bridge, unchanged: `spawn`, `get`, `set`, `remove`, `get_resource`, `set_resource`, `query`, `emit`, `on`. |

Distances are in feet, and a square is 5 ft. Grid math that is too slow in Lua may move to `host.grid`
as Rust. Ask B and the coordinator first.

## State in the ECS (component names and fields)

One entity per combatant:

| Component | Fields |
|---|---|
| `Combatant` | `{ id, name, side = "heroes" or "enemies", kind, level, size }` |
| `Position` | `{ col, row }` (top-left square; a creature larger than Medium covers more squares) |
| `Health` | `{ hp, max, temp }` |
| `Stats` | the stat block in use: AC, speed, abilities, proficiency, saves, skills, damage defenses, attacks, traits |
| `DeathSaves` | `{ successes, failures, stable }` |
| `Conditions` | `{ [name] = { source, ends } }` |
| `Resources` | `{ action, bonus_action, reaction, movement_ft, slots = {...}, uses = {...} }` |

Resources (whole-battle state):

| Resource | Fields |
|---|---|
| `battle.turn` | `{ round, order = {ids}, index, active }` |
| `battle.state` | `{ phase = "setup" or "running" or "ended", winner, reason }` |
| `battle.feed` | Recent events, kept bounded by the runtime. |
| `battle.config` | `{ seed, level_id, scene_id }` |

## The rules interface (C provides `require("rules")`; D and the runtime call it)

| Call | What it does |
|---|---|
| `rules.begin(encounter)` | Validates the encounter table from `encounter.lua`, spawns the combatants, rolls initiative and sets `battle.turn`. |
| `rules.legal_actions(id)` | Returns a list of action tables the combatant may take now, such as `{ kind = "move", path = ... }`, `{ kind = "attack", weapon = ..., target = ... }`, `{ kind = "dash" }`. |
| `rules.apply(id, action)` | Validates and resolves an action. Returns `ok, events` or `false, reason`. All state changes go through the ECS. |
| `rules.end_turn(id)` | Runs end-of-turn effects, then advances to the next combatant: start-of-turn effects, death saves, regeneration. |
| `rules.outcome()` | Returns `nil` while the fight is on, else `{ winner, reason }`. |

D's `turns.lua` drives the loop. On each tick it asks `tactics.lua` which action to take for the
active combatant, calls `rules.apply`, and calls `rules.end_turn` when the turn is done. The dev
server ticks at a readable pace (a delay set in config) and on `POST /dev/battle/step`.

## The snapshot (B exports it; A serves it as `BattleView`)

It contains:

- the grid (from A's floor);
- each combatant's components above;
- `battle.turn`, `battle.state` and the last N feed events;
- `reload = { count, error }`.

The page draws only this snapshot.

## Starting point and fixes

C ports `crates/df-rules/src/tactical/` into Lua. That code was checked against SRD 5.2.1
(`planning/tactical-combat.md` cites the pages). C carries its tests over as Lua tests and fixes
these known defects while porting:

- A club is 1d4 and Light.
- Resistance halves damage before Vulnerability doubles it.
- Stabilising a creature resets its death-save counts.
- An ally's space is difficult terrain.
- A Commoner attacks at +2 and deals +0 damage.
- A monster's proficiency bonus follows its Challenge Rating (Troll and Hill Giant +3).
- An opportunity attack's reach comes from the weapon in hand.
- Reach weapons, such as the Tree Club and Rend, attack at 10 ft.
- Multiattack and Extra Attack are used.
- The Zombie's survive-at-1-HP save is reported.

D ports the enemy tactics in `crates/df-combat/src/tactical.rs`, and fixes:

- A melee creature no longer walks out of reach after it attacks.
- A combatant picks the weapon whose damage type the target is vulnerable to, and avoids one the
  target resists.

Then C and D go on to the rules the Rust engine lacks:

- the 15 conditions;
- temporary hit points;
- surprise;
- Concentration (a CON save at DC 10 or half the damage taken, whichever is higher, up to DC 30);
- spells and spell slots;
- the other classes;
- the Dash, Disengage, Dodge, Help, Hide, Ready, Search and Grapple actions.

## Settled by the runtime (agent B, 2026-12-07)

- The runtime drives the scripts like this. It calls `require("turns").start(require("encounter"))`
  once. Then it calls `require("turns").tick()` once per tick, which plays one action. `step()`
  plays one whole turn.
- `host.draw_result(id)` returns the faces of a `host.request_draw` (`spec = {count, sides}`), or
  nil while the draw is pending.
- `package.path` is `?.lua;?/init.lua;rules/?.lua;data/?.lua;scripts/?.lua`, relative to
  `assets/battle/`.
- The runtime writes `battle.feed` entries as `{seq, name, payload}` and keeps the last 64.
- The snapshot has a `script_error` field, which reports a failed script start or tick.
- Modules must not register `ecs.on` handlers when they load: a reload would register them twice.
- Rust side: `df_battle_script::BattleRuntime::{new, tick, step, reset, snapshot}`. The grid
  comes in through `BattleGrid { size, open, cover, line_of_sight }` with
  `Cover { None, Half, ThreeQuarters, Total }`. Squares outside the grid are not open, are in total
  cover, and are out of sight.
- Lua tests run with `CARGO_TARGET_DIR=artifacts/build/battle-script cargo test -p df-battle-script lua_tests`.
  To run one file, add `DF_BATTLE_LUA_TEST=<file>`. A test file can return a table of named test
  functions, or call `t.test(name, fn)`. The asserts are `t.eq`, `t.ok` and `t.fails`.
