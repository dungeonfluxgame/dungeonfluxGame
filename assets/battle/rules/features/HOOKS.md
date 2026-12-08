# Feature hooks

How class features, species traits, feats, monster traits and lasting spell effects plug into the
battle rules without editing the core modules. The dispatcher is `rules/features/init.lua`; the
plan is `planning/battle-lua.md` ("Every rule, with tests"). Ask C (through the coordinator) for a
hook or a context field that does not exist yet; never edit a core module yourself.

## Defining a feature

A feature module is `rules/features/<name>.lua`, where `<name>` is one of the module names in
`features.MODULES` (the twelve classes, `species`, `feats`, `monsters`). The runtime cannot list a
folder, so a new module name needs C to add it there. A module returns nothing; it only defines:

```lua
local features = require("rules.features")

features.define("evasion", {
    name = "Evasion", page = 51,           -- SRD 5.2.1 page
    save_result = function(ctx, me, params, rules_ctx) ... end,
})
```

`features.define(id, def)` fails on a repeated id or an unknown field. A definition holds:

| Field | What it is |
|---|---|
| `name`, `page` | Display name and SRD page. |
| `uses(stats, params)` | Returns `{ max = n, recharge = ... }` for the feature's limited uses, or nil. |
| `build(stats, params)` | Changes the Stats when the combatant is built, e.g. `stats.attacks_per_action = 2`, an AC formula. |
| any hook below | A function. |

### Who has a feature, and its parameters

A combatant has feature `id` when `Stats.features[id]` is set: `true`, or a table of parameters,
for example `{ evasion = true, sneak_attack = { dice = 4 }, second_wind = { uses = 2 } }`. Every
hook receives that value as `params`. `features.has(view, id)` returns it (nil when absent).

Where the value comes from: the class builds in `rules/stats.lua` (`stats.hero`) for test heroes,
and the character sheet for the party (a key of the sheet's `class_features` becomes
`Stats.features[key] = true` when a module defines that id). Tests give features with
`H.feature(id, name, params)` (below).

## Hooks

Every hook gets the feature owner's view `me`, its `params` and `rules_ctx` (the rules context:
pass it to `state.emit(rules_ctx, name, payload)`, `state.get(rules_ctx, id)`, `state.all(rules_ctx)`).
Context hooks get a `ctx` table first and may change **only** the fields marked *may change*; the
rest are read-only. `ctx.feature` is the id of the feature running.

Order: the owners the core names (listed per hook), each owner's features sorted by id, then auras.
A hook runs for every owner listed, so check who you are: `if ctx.attacker.id ~= me.id then return end`.

| Hook | Signature | Runs | Owners |
|---|---|---|---|
| `attack_roll` | `(ctx, me, params, rules_ctx)` | before the d20 of every attack roll (weapons and spells) | attacker, target; auras on both |
| `attack_hit` | `(ctx, me, params, rules_ctx)` | after hit, miss and Critical Hit are decided, before damage | attacker, target; auras on both |
| `damage_roll` | `(ctx, me, params, rules_ctx)` | after a weapon attack's damage dice are rolled | attacker |
| `damage_taken` | `(ctx, me, params, rules_ctx)` | before any damage is applied (resistance, temp HP, HP) | target, source; auras on the target |
| `save_roll` | `(ctx, me, params, rules_ctx)` | before the d20 of a saving throw | saver, source; auras on the saver |
| `save_result` | `(ctx, me, params, rules_ctx)` | after the save's success is known, before its effects | saver, source; auras on the saver |
| `check_roll` | `(ctx, me, params, rules_ctx)` | before the d20 of an ability check, and of Initiative | checker; auras on the checker |
| `reduced_to_zero` | `(ctx, me, params, rules_ctx)` | when damage would drop the creature from above 0 to 0 HP | target |
| `turn_start` | `(me, params, rules_ctx)` | start of the owner's turn: after actions refresh, timed effects end, Regeneration and uses recharge; before a Death Saving Throw | the creature |
| `turn_end` | `(me, params, rules_ctx)` | end of the owner's turn, after repeated saves (living creatures) | the creature |
| `round_start` | `(me, params, rules_ctx)` | start of every round (round 1 too), for each living creature | every creature |
| `offers` | `(me, list, params, rules_ctx)` | when `rules.legal_actions` lists the active creature's actions (not while Incapacitated) | the active creature |
| `apply` | `(me, action, params, rules_ctx)` | when `rules.apply` gets `{ kind = "feature", feature = id, ... }`, and when a feature reaction is answered | the actor |
| `reaction_offers` | `(event, list, me, params, rules_ctx)` | at a reaction trigger (see below) | every living creature |
| `speed` | `(me, ctx, params)` | whenever Speed is computed | the creature |
| `aura` | `(me, params, rules_ctx)` | while running the context hooks above | every living creature |

### Context fields

**attack_roll** — `attacker`, `target` (views); `mode` (`"melee"` or `"ranged"`); `spell` (spell id
or nil); `entry` (the attack entry of `Stats.attacks`, nil for a spell: `entry.weapon` is the weapon
id, `entry.natural` true for natural weapons); `options` (a weapon attack's options, nil for a spell:
`options.action` is the Attack action as the player or tactics gave it, so a feature reads its own
fields there, e.g. `options.action.cunning_strike`; `options.mode`, `options.savage`, ...);
`distance` (feet); `cover` (`"none"`, `"half"`, `"three_quarters"`). *May change:* `advantage` and `disadvantage` (lists of reason ids: append),
`bonus` (number added to the roll, starts 0), `crit_range` (lowest d20 face that crits, starts 20),
`notes` (list of ids shown in the `attack_roll` event).

**attack_hit** — `attacker`, `target`, `mode`, `spell`, `entry`, `options` (as in attack_roll),
`total` (the roll's total), `ac`, `natural` (the kept d20 face), `roll_mode` (`"advantage"`,
`"disadvantage"` or `"normal"`: how the d20 was rolled after both cancel), `advantage` and
`disadvantage` (the reason lists, read-only here). *May change:* `hit` (true or false), `critical`
(ignored on a miss), `extra_damage` (list of damage parts `{ dice = { count, sides }, bonus = n,
type = "fire" }`; dice double on a Critical Hit; the parts are rolled by the attacker with the
attack's damage), `after_damage` (list of functions with no arguments: on a hit they run right
after the attack's damage is dealt, in order, for weapon and spell attacks; Cunning Strike's
effects. They close over the views they need; write back with `state.put` and emit as usual).

**damage_roll** — `attacker`, `target`, `entry`, `weapon` (true unless a natural weapon),
`critical`, `parts` (the parts that were rolled), `options` (the action's options, e.g.
`savage = false`). *May change:* `rolled` (list of rolled parts `{ type, sides, faces, bonus, total }`:
replace an entry to reroll it).

**damage_taken** — `target`, `source` (view or nil: falls, hazards), `critical`, `melee`, `cause`
(`"attack"`, `"spell"`, `"fall"`, ...), `attack_roll` (true when an attack roll that hit dealt it,
weapon or spell: Uncanny Dodge, Deflect Attacks), `spell`. *May change:* `parts` (list of `{ type, total, faces,
sides, bonus }`: change `total` or `type`, add or remove parts), `resist` (list of damage types the
target resists for this damage: append, e.g. Rage), `notes` (ids shown in the `damage` event).

**save_roll** — `saver`, `ability`, `dc`, `source` (view or nil), `reason` (spell or effect id),
`spell`. *May change:* `advantage`, `disadvantage`, `bonus`.

**save_result** — `saver`, `ability`, `dc`, `source`, `reason`, `spell`, `total` (nil when the save
failed automatically), `auto_fail` (the condition that failed it, or nil), `half` (true when the
effect's damage halves on a success). *May change:* `success`, `damage_multiplier` (0, 0.5 or 1:
the share of the effect's damage taken; default 1 on a failure, 0.5 on a halving success, 0 on any
other success), `changed_by` (your id, when you change `success`).

**check_roll** — `checker`, `ability`, `skill` (or nil), `dc` (or nil), `reason`, `initiative` (true
for an Initiative roll), `proficient` (true when the skill is in `Stats.skill_proficiencies`).
*May change:* `advantage`, `disadvantage`, `bonus`, `min_d20` (a kept d20 below it counts as it:
Reliable Talent sets 10; the check event shows `min_d20` when it applied; ability checks only,
not Initiative).

**reduced_to_zero** — `target`, `source`, `total` (the damage), `critical`, `melee`, `types` (damage
types that got through). *May change:* `hp_after` (starts 0; set it above 0 to keep the creature up),
`kept_up_by` (your id). A melee attacker's choice to knock out wins first.

**speed** — `ctx.speed` (*may change*), `ctx.base` (`Stats.speed`). There is no rules context.
Conditions with Speed 0, Exhaustion, Slow and the like apply after the hook.

### Feature actions: `offers` and `apply`

`offers` appends entries to `list` while the creature can use the feature now:

```lua
{ kind = "feature", feature = "second_wind", bonus_action = true, uses = 1, option = nil, target = nil }
```

Set exactly one of `action = true`, `bonus_action = true` or `reaction = true` for its cost, `uses`
for the uses it spends, `option` when the feature has several choices (each its own entry), and
`target` / `point` when it is aimed. The tactics (D) pick from these entries as they are.

A feature that lets standard actions be taken as a Bonus Action (Cunning Action, Nimble Escape)
needs no `offers`: its `build` adds an entry to `Stats.bonus_actions`, e.g.
`stats.bonus_actions.cunning_action = { options = { "dash", "disengage", "hide" } }`, and the core
offers and resolves `{ kind = "dash" | "disengage" | "hide", bonus_action = true }` (events carry
`cost = "bonus_action"`).

`apply` runs when that entry comes back through `rules.apply(id, action)`. The core has already
checked that the battle runs, that it is `me`'s turn, and that `me` is alive and not Incapacitated.
`apply` checks everything else, spends its own costs and returns `true`, or `false, reason`
(nothing spent):

```lua
apply = function(me, action, params, rules_ctx)
    if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
    if features.left(me, "second_wind") <= 0 then return false, "no_uses" end
    me.res.bonus_action = me.res.bonus_action - 1
    features.spend(me, "second_wind")          -- writes Resources
    ...
    return true
end
```

Write a changed component back with `state.put(view, "res")` (`"health"`, `"conditions"`,
`"stats"`, `"pos"`). Emit an event for every resolved step with its numbers:
`state.emit(rules_ctx, "second_wind", { who = me.id, ... })` (the payload gets `kind = <name>`).

### Limited uses

`Resources.uses[id] = { left, max, recharge }`, recharge one of `"short"`, `"long"`, `"dawn"` (no
recharge during a fight), `"turn"` (refills at the start of the owner's turn) or `"recharge_5_6"`
(at the start of the owner's turn a d6 is rolled; 5 or 6 refills it, with a `recharge` event).

- Declare: `uses = function(stats, params) return { max = params.uses, recharge = "short" } end`.
  The combatant starts the fight with them full.
- Read: `features.left(view, id)`; spend: `features.spend(view, id, count)` (false when too few).
  Both raise an error naming the combatant when `Resources.uses[id]` is anything but a record:
  a test or script that empties a use sets `uses[id].left = 0`, never `uses[id] = 0`.
- A sheet's `limited_uses` entries become the same records (`recharge` from the sheet, else
  `"long"`).

### Reactions

`reaction_offers(event, list, me, params, rules_ctx)` runs for every living creature at a trigger.
Today's trigger is `event.kind = "leaving_square"` (`event.mover`, `event.from`, `event.to`), once
per step of a move, beside the Opportunity Attack offers. Append
`{ reactor = me.id, kind = "feature", feature = id, target = event.mover.id }` when `me` may react
(check `me.res.reaction > 0` and the feature's own condition). The move pauses; the reactor's
`rules.legal_actions` lists `{ kind = "feature", feature = id, reaction = true }` and a decline;
the answer reaches your `apply` with `action.offer` set. `apply` spends the reaction.

Reactions to an attack about to hit, to damage and to a spell being cast do not pause yet. Until
they do, write them in `attack_hit` (Shield-like: raise the target's AC by changing `hit`),
`damage_taken` (Uncanny Dodge: halve `parts`) or `save_result`, decided by the feature's own policy:
check and spend `me.res.reaction` yourself and emit an event saying the reaction was used.

### Auras

```lua
aura = function(me, params, rules_ctx)
    if require("rules.conditions").incapacitated(me) then return nil end
    return { range = 10, affects = "allies",       -- "allies" (with me), "enemies" or "all"
        save_roll = function(ctx, holder, params, rules_ctx, subject)
            if ctx.saver.id == subject.id then ctx.bonus = ctx.bonus + 3 end
        end }
end,
```

The aura's hook functions run for each creature within `range` feet of the holder (the holder
always counts) for the context hooks `attack_roll`, `attack_hit`, `damage_taken`, `save_roll`,
`save_result` and `check_roll`; `subject` is the creature in range the hook is about.

## Areas of effect and line of fire (`rules/area.lua`, `rules/grid.lua`)

One engine for every area: spells, breath weapons, auras and traits. Never compute squares
yourself.

```lua
local area = require("rules.area")
local spec = { shape = "cone", size = 15, source = me, toward = action.toward }   -- see below
local template, reason = area.template(rules_ctx, spec)    -- nil, "no_direction" | "no_origin" | ...
local caught = area.affected(rules_ctx, template, { source = me })   -- { { view, cover }, ... }
local foes, allies = area.sides(me, caught)                -- id lists
state.emit(rules_ctx, "breath_weapon", { who = me.id, area = area.event(template), ... })
```

- **spec**: `shape` (`"cone" | "cube" | "cylinder" | "emanation" | "line" | "sphere"`), `size` (feet:
  radius, length or side), and either `origin = { col, row }` (a point of origin on a square) or
  `source = view` (from a creature: an Emanation, a Sphere on itself, a Cone, Cube or Line from it).
  Cone, Cube and Line need `toward = { col, row }` (the aim). Optional: `height` (Cylinder, feet;
  default its size), `width` (Line, feet; default 5), `include_origin = true` (a Cone's, Cube's or
  Line's origin square, or an Emanation's source, is in the area: the SRD's "unless its creator
  decides otherwise").
- **template** → `{ shape, origin = { col, row, h }, size_ft, height_ft, width_ft, toward, squares }`.
  `h` is the origin's floor height in metres. Squares behind Total Cover from the origin are left out.
- **affected(ctx, template, opts)** → each living creature with any square of its space in the
  area, `{ view, cover }` (`cover` = terrain cover from the origin to its best square: pass it to
  `saves.roll(..., { cover = entry.cover })` for a Dexterity save). The source is left out unless
  `opts.include_source = true` (a Sphere centred on the caster that says so).
- **sides(caster, affected)** → `foes, allies` id lists (the caster counts as an ally when caught).
- **event(template)** → the `area` field every area event carries: `{ shape, origin, size_ft,
  height_ft, width_ft, squares }` (the page draws it).
- **offers(ctx, caster, aim, range, build, opts)** → candidate aims: `aim = "point"` (each square of
  a living foe and the square between two foes, within `range` feet and seen) or `"toward"` (each
  foe and the 8 directions). `build(square)` returns the spec for that aim. Each offer is
  `{ point | toward, area, affected, foes, allies }`, only those catching a foe.
- **point_in_range(ctx, caster, square, range)** → `ok, reason, distance` (`"out_of_range"`,
  `"no_line_of_sight"`, `"no_floor"`).

Geometry (the module header has the rules): Sphere, Cylinder and Emanation measure by grid
distance (diagonals 5 ft) with the floor height as one more axis, so a 20-ft Sphere is 9 by 9
squares; Cone and Line are straight 3D lines from the origin (a 15-ft Cone is 7 squares straight,
6 on a diagonal); a Cube starts beside its origin and extends `size` away.

Spells get all of this from their data: `area = { shape, size, origin = "self" | "point", height,
width, include_caster }`. Cast options for area spells carry `point` or `toward`, `foes` and
`allies` (and `target` when the point is a foe's square); the `spell_cast` event carries `area`;
`plan.inside` is the affected list.

Line of fire (`rules/grid.lua`): `grid.distance(a, b)` and `grid.distance_between(...)` count the
floor height difference (the larger of flat and vertical, the height to the nearest 5 ft);
`grid.line_of_sight(a, b)` is eyes to eyes in 3D (eye = 0.75 of the figure height,
`grid.eye_m(view)`); `grid.cover(ctx, attacker, target, everyone)` is terrain cover in 3D (eyes to
the middle of the target, `grid.body_m(view)`) plus Half Cover from creatures by the corner method;
`grid.terrain_cover(fc, fr, fh, tc, tr, th)` and `grid.sees_point(...)` are the raw 3D queries
(heights in metres above each floor). Total Cover refuses an attack (`"total_cover"`); attacks out
of long range are not offered; long range gives Disadvantage. In tests, `t.grid({ cols, rows,
heights = { { col, row, metres } }, walls = { { c1, r1, c2, r2 } }, no_floor = { { col, row } } })`
at the top of a file gives the file a real grid with 3D sight; `H.grid({ cover = fn })` stubs a
2D answer that also serves the 3D query.

## Worked example: Evasion, with its tests

```lua
-- rules/features/rogue.lua (E's file)
local features = require("rules.features")
local conditions = require("rules.conditions")

-- Evasion (Monk p. 51, Rogue p. 63): on a Dexterity save against an effect that halves its damage,
-- no damage on a success and half on a failure; not while Incapacitated.
features.define("evasion", {
    name = "Evasion", page = 63,
    save_result = function(ctx, me)
        if ctx.saver.id ~= me.id or ctx.ability ~= "dex" or not ctx.half then return end
        if conditions.incapacitated(me) then return end
        ctx.damage_multiplier = ctx.success and 0 or 0.5
    end,
})
```

```lua
-- rules/tests/classes/rogue_test.lua
local H = require("rules.tests.helper")
local rules = require("rules")

local function start()
    H.start({ heroes = { { id = "wizard", class = "wizard", level = 5, col = 1, row = 1 },
                         { id = "rogue", col = 10, row = 1 } },          -- a Fighter build stands in
              monsters = { { id = "foe", kind = "ogre", col = 15, row = 15 } } })
    H.feature("rogue", "evasion")
    H.activate("wizard")
end

H.test("Evasion: a successful Dexterity save against Fireball takes no damage", function()
    start()
    H.rig({ { 6, 6, 6, 6, 6, 6, 6, 6 }, { 20 } })   -- 8d6 = 48 fire, then the rogue's save
    rules.apply("wizard", { kind = "cast", spell = "fireball", point = { col = 10, row = 1 } })
    t.eq(H.view("rogue").health.hp, H.view("rogue").health.max)
end)

H.test("Evasion: a failed save takes half; not while Incapacitated", function()
    start()
    H.rig({ { 6, 6, 6, 6, 6, 6, 6, 6 }, { 2 } })
    rules.apply("wizard", { kind = "cast", spell = "fireball", point = { col = 10, row = 1 } })
    t.eq(H.view("rogue").health.max - H.view("rogue").health.hp, 24)
end)
```

The same example runs in `rules/tests/features_test.lua` under the id `example_evasion`, beside a
test-only feature for every hook: copy from there.

## Test helpers (`rules/tests/helper.lua`)

| Call | Does |
|---|---|
| `H.start({ heroes = {...}, monsters = {...} })` | Begins a battle with dice fixed at 10 for initiative. A hero entry is `{ id, class, build, level, col, row }` (default a level 3 Fighter) or `{ sheet = <sheet table>, col, row }`; a monster `{ id, kind, col, row }` (kinds in `data/monsters.lua`). |
| `H.feature(id, name, params)` | Gives combatant `id` the feature (its `build` runs, its uses start full). |
| `H.activate(id)` | Makes `id` the active creature and starts its turn. |
| `H.rig({ {faces}, {faces}, ... })` | Rigs the next rolls in order; each list must have as many faces as the roll has dice. `H.left()` is how many are unused. `H.constant(face)` makes every die show `face`. |
| `H.view(id)`, `H.ctx()` | A fresh view of a combatant; a fresh rules context. |
| `H.patch(id, field, fields)` | Merges fields into a component (`"health"`, `"res"`, `"pos"`, ...). |
| `H.give(id, condition, instance)`, `H.drop(id, condition)` | Adds or removes a condition. |
| `H.place(id, col, row)` | Moves a combatant. |
| `H.named(events, name)`, `H.find(list, wanted)` | Payloads of the events called `name`; the first entry of a list that has all of `wanted`'s fields. |
| `H.test(name, fn)` | A test that always restores the dice and grid stubs. |
| `t.eq(got, expected, message)`, `t.ok(value, message)` | The runner's assertions (deep equality). |

Run one file: `development/battle-lua-test.sh rules/tests/classes/rogue_test.lua` (paths from
`assets/battle/`); the whole suite with no arguments. The runner reads every `*_test.lua` under
`rules/tests/` and `scripts/tests/`, subfolders included; other `.lua` files beside them (a `kit.lua`)
are helpers it skips.

## Where the core still decides inline

These still live in the core modules until their owner moves them onto hooks: Bless, Bane,
Guidance, Hunter's Mark, Resistance, Sanctuary, Shield, Spirit Guardians and the other spells
(`rules/spells.lua`, F's); Potent Cantrip and Disciple of Life (`rules/spells.lua`, E's); Undead
Fortitude, Regeneration, Pack Tactics, Nimble Escape and Multiattack (monster traits, F's);
Weapon Mastery properties, Light and Nick, Cleave (core weapon rules, C's).
