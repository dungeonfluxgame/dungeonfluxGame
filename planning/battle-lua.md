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
- `host.grid.height(col, row)` returns the floor height in metres. It returns nil when the square
  has no floor or is off the grid. A square with no floor is not open.
- `host.grid.wall(from_col, from_row, to_col, to_row)` returns true when solid voxels stand between
  the centres of two adjacent squares at body height (0.3 m to 1.8 m above the higher floor). It
  also returns true when either square is off the grid. It may return false for squares that are
  not adjacent, so ask only about neighbours.
- A Lua test file chooses its grid by calling `t.grid{ cols=, rows=, heights={{col,row,m},...},
  no_floor={{col,row},...}, walls={{fc,fr,tc,tr},...} }` once at the top level. All the tests in the
  file use that grid. Squares that are not listed stand at height 0. Walls block both ways. The
  default grid is 20 by 20 and flat.
- `battle.party` holds the game's hero sheets, unchanged: a list of tables in the schema the table
  host writes. The server passes them in `BattleConfig::party`. The runtime writes them before
  `turns.start` and again after every reset, and never changes them. It is an empty list when the
  battle has no game heroes, and always empty in Lua tests. Fight state stays in the combatants'
  components.
- `host.grid.cover3d(fc, fr, fh, tc, tr, th)` returns the same answers as `cover`, and
  `host.grid.sight3d(fc, fr, fh, tc, tr, th)` returns a bool. `fh` is the attacker's eye height and
  `th` is the height of the point aimed at, both in metres above that square's floor. The eye
  height is 0.75 of the figure's height. Both are answered from the voxels. When either square is
  off the grid they return `"total"` and false. In a `t.grid` test grid, a line is blocked by a wall
  it crosses less than 1.8 m above the higher floor, and by any square in between whose floor is
  above the line.
- Lua tests run with `CARGO_TARGET_DIR=artifacts/build/battle-script cargo test -p df-battle-script lua_tests`.
  To run one file, add `DF_BATTLE_LUA_TEST=<file>`. A test file can return a table of named test
  functions, or call `t.test(name, fn)`. The asserts are `t.eq`, `t.ok` and `t.fails`.

## Floor heights, walls and pathing (owner request, 2026-12-07)

Movement must respect the scan's collision and its floor height changes. The work is split
like this:

- **A** works out the facts from the level's collision voxels, for each square of the floor grid:
  - its floor height in metres (none when the square has no floor);
  - for each pair of adjacent squares, orthogonal and diagonal, whether solid voxels stand between
    the two square centres at body height. Body height runs from 0.3 m above the higher floor to
    1.8 m above it.
- **B** adds to `BattleGrid`, and to `host.grid` for Lua:
  - `height(col, row)` returns metres, or nil when the square has no floor;
  - `wall(from_col, from_row, to_col, to_row)` returns true when solid voxels block the way
    between two adjacent squares.
- **C** decides what those facts mean, in `rules/movement.lua`. Thresholds live in
  `data/movement.lua`, not in Rust. The rules:
  - A height change of up to 0.3 m is an ordinary step.
  - A rise above 0.3 m is a climb: each foot of climbing costs 1 extra foot of movement
    (SRD 5.2.1 "Climbing"). Rises above 1.5 m cannot be climbed without a climb speed or a check.
  - A drop costs nothing extra (owner goal 2026-12-08, SRD 5.2.1 only). A drop of 10 ft or more
    is a fall (SRD 5.2.1 "Falling"): 1d6 bludgeoning damage per 10 ft, at most 20d6, and the
    creature lands Prone; a willing fall ends the move, and legal moves mark it (`fall_ft`). A
    flier or a creature with a climb speed comes down without falling. Forced movement over such a
    drop falls the same way.
  - Legal moves mark each step that climbs with its extra feet (`climb_ft`).
  - A wall blocks the move.
  - A diagonal move may not cut a corner: both orthogonal neighbours must be passable.
  - Difficult terrain, occupied squares and creature size apply as before.
  - `rules.legal_actions` offers paths that follow these rules, found with A* over move cost,
    with the cost in feet.
- **D**'s tactics use those paths as they are.
- **A**'s page shows each square at its own floor height. It draws the walls between squares, and
  marks climb and drop edges.

## Every rule, with tests (owner request, 2026-12-07)

The owner asked for every combat rule and ability, including play styles built on them and
things like Evasion, with hundreds of tests that all pass. The work is split as follows.

### Who owns what

| Agent | Owns | Covers |
|---|---|---|
| **C**, core | `rules/*.lua` (core modules), `rules/features/init.lua` (the hook dispatcher), `rules/tests/*_test.lua`, `data/conditions.lua`, `data/movement.lua`, `data/weapons.lua`, `rules/COVERAGE.md` | Every general combat rule in SRD 5.2.1, the spellcasting engine and the hook dispatcher below |
| **E**, classes | `rules/features/<class>.lua` for the 12 classes, `rules/features/species.lua`, `rules/features/feats.lua`, `data/classes/*.lua`, `rules/tests/classes/*_test.lua` | Every SRD class level 1 to 20 with its SRD subclass, the species traits, and the feats (origin, general, fighting style and epic boons) |
| **F**, spells and monsters | `data/spells/*.lua`, `rules/spells/*.lua` (per-spell effects), `data/monsters/*.lua`, `rules/features/monsters.lua`, `rules/tests/spells/*_test.lua`, `rules/tests/monsters/*_test.lua` | Every SRD spell usable in a fight, and every SRD stat block with its traits, actions, reactions and legendary actions |
| **D**, play styles | `scripts/` and `scripts/tests/` | Tactics for each class, build and monster archetype, and scenario tests that show each play style working |

C's general rules are:

- actions: Attack, Dash, Disengage, Dodge, Help, Hide, Influence, Magic, Ready, Search, Study and
  Utilize;
- Grapple and Shove;
- two-weapon fighting and weapon masteries;
- cover;
- falling, suffocation and underwater combat;
- mounted combat;
- surprise;
- Exhaustion and the other conditions;
- temporary hit points;
- resistance, vulnerability and immunity;
- death and dying;
- size and space, and squeezing;
- flying and climbing;
- vision, light and obscurement, and invisible attackers;
- readied actions and reactions.

C's spellcasting engine covers:

- spell slots and Pact Magic slots;
- casting time and components;
- the one-spell-slot-per-turn rule;
- concentration;
- attack rolls and saving throws;
- areas of effect on the grid;
- ritual casting (out of a fight);
- upcasting.

### Hooks: how features plug into the core

Features are data plus hooks, never edits to the core modules. A feature module calls
`features.define(id, def)`. A combatant's `Stats.features` lists feature ids with their parameters,
such as `{ evasion = true, sneak_attack = { dice = "4d6" } }`.

The core calls the hooks below at fixed points. A hook gets a context table and may change only the
fields this list says it may change.

| Hook | When it runs and what it may change |
|---|---|
| `offers(view, list)` | Adds actions this feature makes available now, such as Rage, Cunning Action or Flurry of Blows. Each has `kind = "feature"`, `feature = id` and its cost (`action`, `bonus_action`, `reaction`, `uses`). |
| `apply(view, action, ctx)` | Resolves a feature's own action. Returns `ok, events`. |
| `attack_roll(ctx)` | Runs before the d20. May change `ctx.advantage`, `ctx.disadvantage`, `ctx.bonus`, `ctx.crit_range` and `ctx.notes`. Examples: Reckless Attack, Bless. |
| `attack_hit(ctx)` | Runs after a hit or miss is decided. May add to `ctx.extra_damage` (a list of dice and type), turn a miss into a hit when a feature allows it, or change `ctx.critical`. Examples: Sneak Attack, Divine Smite, Hunter's Mark, Brutal Strike. |
| `damage_taken(ctx)` | Runs before the damage is applied. May change `ctx.parts` (each part's amount and type) and `ctx.resist`. Examples: Rage resistance, Uncanny Dodge, Deflect Attacks. |
| `save_roll(ctx)` | Runs before the d20. May change `advantage`, `disadvantage` and `bonus`. Examples: Aura of Protection, Danger Sense, Bless. |
| `save_result(ctx)` | Runs after the save. May change `ctx.success` and `ctx.damage_multiplier` (0, 0.5 or 1). Examples: Evasion, Legendary Resistance, Indomitable. |
| `check_roll(ctx)` | Changes an ability check the same way `save_roll` changes a save. |
| `turn_start(view)` | Runs at the start of the creature's turn. |
| `turn_end(view)` | Runs at the end of the creature's turn. |
| `round_start()` | Runs at the start of each round. |
| `reaction_offers(event, list)` | Offers reactions to an event: an attack about to hit, a spell being cast, a creature leaving reach, damage taken. Examples: Shield, Counterspell, Uncanny Dodge, Sentinel. |
| `reduced_to_zero(ctx)` | Runs when a creature drops to 0 hit points. May set `ctx.hp_after = 1`. Examples: Relentless Rage, Relentless Endurance, Undead Fortitude. |
| `speed(view, ctx)` | Changes movement. Examples: Fast Movement, Unarmored Movement. |
| `aura(view)` | Declares a range and an effect that apply to other creatures, through the hooks above. Example: Aura of Protection. |

Limited uses live in `Resources.uses[id] = { left, max, recharge = "short" | "long" | "turn" | "dawn" | "recharge_5_6" }`.

### Testing

- Each rule, feature, spell and stat-block trait gets at least one test that shows its effect with
  the numbers, and one test of its limit. Examples of a limit: the uses running out, the feature
  not applying when wearing heavy armour, or the feature only working once per turn.
- `rules/COVERAGE.md` lists every SRD item with its SRD page, its module, its tests and its status.
  An item counts as done only when its tests pass.
- Run all the tests with `CARGO_TARGET_DIR=artifacts/build/battle-script cargo test -p df-battle-script lua_tests`.
  Each agent runs its own files with `DF_BATTLE_LUA_TEST=<file>` and the whole suite before it
  hands off.
- Nobody breaks another agent's tests. If you need a hook or a field that does not exist yet, ask C
  through the coordinator and keep going with something else meanwhile.

## Line of fire and areas of effect (owner request, 2026-12-07)

### Line of fire (C, using A's grid)

An attack or a spell needs line of sight from the attacker and line of effect to the target:

- **Line of sight from the voxels.** `host.grid.line_of_sight` and `host.grid.cover` come from the
  scan's collision voxels. A works out sight and cover in 3D. Each square's floor height counts, and
  each creature's eye height counts: 0.75 of its figure height above its floor. A wall, a pillar or
  a ledge blocks sight or gives cover. Agent A adds
  `host.grid.cover3d(fc, fr, fh, tc, tr, th)`, where `fh` and `th` are eye or target heights in
  metres above each square's floor. It returns the same set of answers as `cover`.
- **Creatures give cover.** In C's rules, a creature standing between the attacker and the target
  gives Half Cover (SRD 5.2.1 "Cover"). C finds those creatures with the SRD corner method on the
  grid, using the creatures in the ECS.
- **Cover changes the numbers.** Half Cover is +2 to AC and Dexterity saves. Three-Quarters Cover is
  +5 to both. Total Cover means the creature cannot be targeted directly, and an area of effect does
  not reach it.
- **Distance on the grid.** Ranged attacks and spells use the grid distance, counted every square
  as 5 ft (diagonals included), plus any height difference. Long range gives Disadvantage. Beyond
  long range the attack is not offered.

### Areas of effect (C: the engine; F: each spell's area; D: aiming; A: drawing)

- **Shapes.** C supports all of SRD 5.2.1's shapes: Cone, Cube, Cylinder, Emanation, Line and Sphere.
  Each shape has its point of origin and size, and uses SRD 5.2.1's rules for which squares are
  in the area:
  - A Sphere, Cylinder or Emanation covers a square when the area includes the square's centre.
  - A Cone or Line covers a square the same way, measured from the point of origin.
  - A Cube covers a square when the cube includes its centre.
  - A Cylinder's height and a Sphere's radius count in the vertical direction too, using the floor
    heights.
- **Blocking.** The area reaches a square only along an unblocked line of effect from the point of
  origin. A wall between the origin and a square keeps the area out of it.
- **Targets.**
  - Every creature with any of its squares in the area is affected, unless the spell excludes it.
  - The caster is affected only when the spell says so: a Sphere centred on the caster, or an
    Emanation that names it. An Emanation never includes the caster's own space, unless the spell
    says otherwise.
- **Offers.** `rules.legal_actions` offers area spells with candidate points of origin. For each one
  it gives the creatures the area would affect, split into foes and allies, so tactics can choose.
- **Events.** The event says `area = { shape, origin = {col, row, h}, size_ft, squares = {...} }`.
  A draws the template on the page for about 1.5 s: the area's squares on the floor in the
  spell's colour, and the cone or line outline.
- **Aiming (D).** Tactics pick the point of origin that catches the most foe hit points, and take
  allies only when a feature removes them from the area (Sculpt Spells, Careful Spell). They also
  avoid putting the caster's own side in a Fireball.
- **Data (F).** Each spell's area is data: shape, size, and where its point of origin may be
  (`self` or `point within range`). Effects such as Spirit Guardians move with the caster as an
  Emanation, and Wall of Fire places a line of squares.

### Tests

Each of these gets tests with numbers:

- a wall that blocks sight;
- a creature between attacker and target giving Half Cover (+2 AC);
- Three-Quarters Cover giving +5 to a Dexterity save;
- Total Cover refusing a target;
- long range giving Disadvantage;
- Fireball's 20 ft radius covering the right squares on a grid, and a wall keeping it out of a
  room;
- a 15 ft Cone from each of the 8 directions;
- a 100 ft Line stopped by a wall;
- an Emanation following the caster;
- Sculpt Spells leaving allies out;
- a Fireball reaching a creature on a ledge 6 m up only when the Sphere includes it.

## Haiku workers (owner request, 2026-12-07)

The scripting is split over about 32 Haiku agents. Each one gets one narrow slice and owns only
that slice's files. Leads:

- **C** owns the core and the hooks.
- **E** leads the classes.
- **F** leads the spells and the monsters.
- **D** leads the play styles.

Before any Haiku starts, the leads publish the patterns it copies:

- `rules/features/HOOKS.md` (C);
- `artifacts/tmp/battle-splat/PATTERN-classes.md` (E);
- `PATTERN-spells.md` and `PATTERN-monsters.md` (F).

| Slices | Agents | Files per slice |
|---|---|---|
| Classes: barbarian, bard, cleric, druid, monk, paladin, ranger, sorcerer, warlock, wizard | 10 | `rules/features/<class>.lua`, `data/classes/<class>.lua`, `rules/tests/classes/<class>_test.lua` |
| Species, feats | 2 | `rules/features/species.lua` or `feats.lua`, with matching tests |
| Spells: level 0, 1 a-l, 1 m-z, 2 a-l, 2 m-z, 3 a-l, 3 m-z, 4, 5, 6, 7, 8-9 | 12 | `data/spells/<slice>.lua`, `rules/spells/<slice>.lua`, `rules/tests/spells/<slice>_test.lua` |
| Monsters by CR: 0, 1/8, 1/4, 1/2, 1, 2, 3-4, 5-8 | 8 | `data/monsters/cr_<band>.lua`, `rules/tests/monsters/cr_<band>_test.lua` |

Monster traits go in `rules/features/monsters.lua`, which belongs to F. A Haiku that needs a new
trait writes it as a local function in its own monster file, under `-- TRAIT:`, and F moves it
into `rules/features/monsters.lua`.

Each Haiku:

- runs its own files with `development/battle-lua-test.sh <files>`;
- runs the whole suite with `development/battle-lua-test.sh` before it hands off;
- edits nothing outside its own slice;
- writes a missing hook or field to `artifacts/tmp/battle-splat/requests-<slice>.md` and goes on.

## Handheld control (agent HAND, 2026-12-08)

A player can play one hero from a phone at `/hand?level=<id>&hero=<id>` (crate `df-battle-hand`).
The page only draws. The Lua scripts decide what is legal, and the host re-checks every choice.

- **State.** The `battle.hand` resource holds the claims. The host writes `controlled[id]` and
  `queued[id] = { option, stamp }`. The scripts own the rest:
  - `stamp`;
  - `waiting = { id, stamp, offered }`;
  - `chosen`, `played` and `refused`.
- **The hold.** `scripts/hand.lua` is called from `turns.tick`, just before tactics would choose.
  - When the actor (the active combatant, or a reactor on a paused move) is claimed, `hand.hold`
    publishes its `rules.legal_actions` list under a new stamp, and the tick returns `"waiting"`.
  - A queued `"<stamp>:<index>"` is played through `tactics.choose` (`hand.take`) only when its
    stamp is current, its index is in the list, and the offered entry is still legal and unchanged.
  - Otherwise the choice is refused with `stale`, `unknown_option` or `changed`, and the hero keeps
    waiting.
  - A rules refusal of a claimed hero's choice never ends its turn.
- **Pace.** While a phone is waiting, the host plays no paced ticks and no dev steps. There is no
  timeout default: the battle waits for the player.
- **Rolling from the phone (agent DICE).** When a phone-played hero draws dice, the Rust runtime
  (`df-battle-script` `battle.rs`) undoes the whole tick from a checkpoint and publishes
  `battle.hand.draw_waiting = { id, kind, count, sides, stamp }`. The host writes `rolled[id]` when
  the phone rolls, and the tick plays again with the same seeded faces; both fields are then
  cleared. While a draw waits, the phone's Act is refused `roll_first`. No timeout here either.
- **Replay.** Each claim, release or choice is one host write followed by one tick, recorded as one
  step (`RecordedStep.writes`). A re-simulated step applies its writes before the tick, so a
  hand-played battle seeks back and forth without diverging.
- **Claims across battles.** A restart keeps the claims. After the battle ends, a claim or release
  is kept for the next battle.

## Performance contract (agent OPT, 2026-12-08)

Measured in `planning/battle-integration.md` ("Measurements"). Script authors can rely on these:

- **Path search prices.** `grid.search` (and so `movement.reachable` and paths) asks each
  `opts.extra(col, row)` and `opts.multiplier(col, row)` once per square per search. A price must
  depend only on the square and the world as it stands when the search starts.
- **Sight and cover.** `host.grid.cover3d` and `host.grid.sight3d` answers are remembered for the
  battle's grid (the floor never changes during a battle). Asking again is cheap; the answer is
  the same.
- **Live reload.** The runtime looks for saved scripts before each tick, step, reset, restore and
  resource write, and at least every 250 ms while idle; a read (snapshot, checkpoint, resource
  read) may see a save up to 250 ms late.
