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
| `status = true` | A status of the same name carries the hooks (below). |
| any hook below | A function. |

**Hooks carried by a status.** A definition with `status = true` also runs for every creature that
bears a status of its id (a spell's effect on its target: Vicious Mockery, Faerie Fire), unless that
creature has it as a Stats feature too. Context hooks get `(ctx, bearer, status_entry, rules_ctx)`
(`status_entry.instances[i].source` is who put it there); `turn_start`/`turn_end`/`round_start` get
`(bearer, status_entry, rules_ctx)`. The hooks end with the status. Every definition made in a
spell slice (`rules/spells/<slice>.lua`, which `features.load` requires through `rules.spells.all`)
is a status definition without the flag; elsewhere a definition without it is a feature only, so a
status that merely shares a feature's name runs nothing.

### Who has a feature, and its parameters

A combatant has feature `id` when `Stats.features[id]` is set: `true`, or a table of parameters,
for example `{ evasion = true, sneak_attack = { dice = 4 }, second_wind = { uses = 2 } }`. Every
hook receives that value as `params`. `features.has(view, id)` returns it (nil when absent).

Where the value comes from: one shared path, `stats.set_features(stats, ids, params, read)`: every
id a module defines is set to `params[id]`, else `true` (a module given `true` derives its numbers
from `data/classes/<class>.lua` at `Stats.level`).

- Builds (`stats.hero(class, build, level)`, levels 1-20): the class features gained by that level,
  the subclass features when `build.subclass` is the class's subclass, species traits by level,
  `build.feats` (`fighting_style = "x"` as `fighting_style_x`) and `build.choices[level]`; params
  from `build.params`. `build.lineage` applies the Elven/Gnomish Lineage (speed, darkvision) or the
  Fiendish Legacy (resistances).
- Character sheets (`rules/sheet.lua`): the keys of `class_features` and `species_traits`; params
  from `feature_choices[id]` (a field the Rust sheet does not have yet).
- Monsters (`stats.monster`): the stat block's `traits`.

Tests give features with `H.feature(id, name, params)` (below).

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
| `check_result` | `(ctx, me, params, rules_ctx)` | after an ability check's total and success are known (not Initiative) | checker; auras on the checker |
| `death_save` | `(ctx, me, params, rules_ctx)` | before the d20 of a Death Saving Throw | the dying creature; auras on it |
| `condition_immunity` | `(ctx, me, params, rules_ctx)` | before one of the 15 conditions is added | the target; auras on it |
| `action_done` | `(ctx, me, params, rules_ctx)` | after `rules.apply` resolves an action or a reaction answer | the actor |
| `damage_dice` | `(ctx, me, params, rules_ctx)` | before a weapon attack's damage dice are rolled | attacker |
| `concentration` | `(ctx, me, params, rules_ctx)` | when damage calls for a Concentration save, before it | the concentrating creature; auras on it |
| `initiative_order` | `(ctx, me, params, rules_ctx)` | right after Initiative sets the turn order | every combatant |
| `heal_roll`, `slot_spend`, `spell_hit` | `(ctx, me, params, rules_ctx)` | spell healing dice, a slot being spent, each spell attack beam: run by G's `rules/spells.lua` (see "Spell engines (G)") | the caster |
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
`notes` (list of ids shown in the `attack_roll` event), `forgo_advantage` (true: the roll gives up
its Advantage, e.g. Brutal Strike; the list is emptied and `forgo_advantage` is noted). Removing
your own reason from `advantage` or `disadvantage` is allowed too.

**attack_hit** — `attacker`, `target`, `mode`, `spell`, `entry`, `options` (as in attack_roll),
`total` (the roll's total), `ac`, `natural` (the kept d20 face), `roll_mode` (`"advantage"`,
`"disadvantage"` or `"normal"`: how the d20 was rolled after both cancel), `advantage` and
`disadvantage` (the reason lists, read-only here). *May change:* `hit` (true or false), `critical`
(ignored on a miss), `extra_damage` (list of damage parts `{ dice = { count, sides }, bonus = n,
type = "fire" }`; dice double on a Critical Hit; the parts are rolled by the attacker with the
attack's damage), `after_damage` (list of functions with no arguments: on a hit they run right
after the attack's damage is dealt, in order, for weapon and spell attacks; Cunning Strike's
effects. They close over the views they need; write back with `state.put` and emit as usual),
`total` (a changed total decides the hit when no feature set `hit` itself; a natural 1 still misses
and a Critical Hit still hits: Boon of Fate).

**damage_roll** — `attacker`, `target`, `entry`, `weapon` (true unless a natural weapon),
`critical`, `parts` (the parts that were rolled), `options` (the action's options, e.g.
`savage = false`). *May change:* `rolled` (list of rolled parts `{ type, sides, faces, bonus, total }`:
replace an entry to reroll it).

**damage_taken** — `target`, `source` (view or nil: falls, hazards), `critical`, `melee`, `cause`
(`"attack"`, `"spell"`, `"fall"`, ...), `attack_roll` (true when an attack roll that hit dealt it,
weapon or spell: Uncanny Dodge, Deflect Attacks), `spell`. *May change:* `parts` (list of `{ type, total, faces,
sides, bonus }`: change `total` or `type`, add or remove parts), `resist` (list of damage types the
target resists for this damage: append, e.g. Rage), `ignore_resistance` (damage types whose
Resistance this damage ignores: Elemental Adept, Overcome Defenses; Immunity still applies),
`notes` (ids shown in the `damage` event).

**save_roll** — `saver`, `ability`, `dc`, `source` (view or nil), `reason` (spell or effect id),
`spell`. *May change:* `advantage`, `disadvantage`, `bonus`.

**save_result** — `saver`, `ability`, `dc`, `source`, `reason`, `spell`, `against` (the condition
the save is against, or nil), `natural` (the kept d20, nil when the save failed automatically),
`total` (nil when the save failed automatically), `auto_fail` (the condition that failed it, or nil), `half` (true when the
effect's damage halves on a success). *May change:* `success`, `damage_multiplier` (0, 0.5 or 1:
the share of the effect's damage taken; default 1 on a failure, 0.5 on a halving success, 0 on any
other success), `changed_by` (your id, when you change `success`), `natural` and `total` (a reroll
or a die added after the roll: Countercharm, Boon of Fate; the `saving_throw` event shows the new
numbers with `rerolled_from = { kept, total }`, and when you leave `success` alone it follows the new
total, as does the default damage share).

**check_roll** — `checker`, `ability`, `skill` (or nil), `dc` (or nil), `reason`, `initiative` (true
for an Initiative roll), `proficient` (true when the skill is in `Stats.skill_proficiencies`).
*May change:* `ability` (the check uses another ability: Primal Knowledge), `advantage`,
`disadvantage`, `bonus`, `min_d20` (a kept d20 below it counts as it:
Reliable Talent sets 10; the check event shows `min_d20` when it applied; ability checks only,
not Initiative).

**check_result** — `checker`, `ability`, `skill`, `dc`, `reason`, `success` (nil without a DC).
*May change:* `total` (add a die after the roll: Bardic Inspiration, Tactical Mind), `natural` (the
kept d20; set it to treat the roll as another face: Stroke of Luck sets 20; the total moves with
it), `notes` (ids, shown as the check event's `changed_by`). The success is recomputed from the
new total.

**death_save** — `saver`. *May change:* `advantage`, `disadvantage` (lists), `revive_min` (the
lowest face that counts as a 20, starts 20: Defy Death sets 18). The `death_save` event shows
`mode`, the lists and `revive_min` when it changed.

**condition_immunity** — `target`, `condition`, `source` (view or nil). *May change:* `immune`
(true refuses the condition: event `condition_immune`). A status instance with
`condition_immunity = { condition ids }` also grants it while it lasts (Mindless Rage).

**action_done** — `actor`, `action` (as given), `used` (list of `"action"`, `"bonus_action"`,
`"reaction"` the action spent; empty for a move). Read-only: start your effect from here (Blink
Steps offers, Merge with Shadows ends, Fleet Step).

**reduced_to_zero** — `target`, `source`, `total` (the damage), `critical`, `melee`, `types` (damage
types that got through). *May change:* `hp_after` (starts 0; set it above 0 to keep the creature up),
`kept_up_by` (your id). A melee attacker's choice to knock out wins first.

**damage_dice** — `attacker`, `target`, `entry`, `critical`, `options`. *May change:* `parts` (the
damage parts before they are rolled: Martial Arts replaces the die).

**concentration** — `caster`, `spell` (the spell concentrated on), `damage`, `dc`. *May change:*
`keep` (true: no save, Concentration holds; event `concentration_kept`: Relentless Hunter).

**initiative_order** — `order` (ids, first to act first), `initiative` (`by_id` totals). *May
change:* `order` and `initiative` (Alert's Initiative Swap), `notes` (ids, shown in the
`initiative_order` event, emitted only when the order changed).

**speed** — `ctx.speed` (*may change*), `ctx.base` (`Stats.speed`). There is no rules context.
Conditions with Speed 0, Exhaustion, Slow and the like apply after the hook.

### Feature actions: `offers` and `apply`

An offer costs nothing by itself: `apply` spends what the feature's rule spends (an action, a Bonus
Action, a use, a slot), so a free action is an offer whose `apply` spends nothing.
`movement.grant_free_move(ctx, view, source, { provokes, feet })` gives movement at once (half
Speed by default); it provokes Opportunity Attacks only with `provokes = true`.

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

`Resources.uses[id] = { left, max, recharge }`, recharge one of `"short"`, `"short_one"` (one use
back on a Short Rest, all on a Long Rest: Channel Divinity), `"long"`, `"dawn"` (no
recharge during a fight), `"turn"` (refills at the start of the owner's turn) or a stat block's
Recharge: `"recharge_4_6"`, `"recharge_5_6"`, `"recharge_6"` (at the start of the owner's turn a d6
is rolled; `features.RECHARGE_FACE[recharge]` or higher refills it, with a `recharge` event).

- Declare: `uses = function(stats, params) return { max = params.uses, recharge = "short" } end`.
  The combatant starts the fight with them full.
- Read: `features.left(view, id)`; spend: `features.spend(view, id, count)` (false when too few).
  Both raise an error naming the combatant when `Resources.uses[id]` is anything but a record:
  a test or script that empties a use sets `uses[id].left = 0`, never `uses[id] = 0`.
- Rests happen outside the fight: `features.rest(view, "short" | "long")` refills the records as
  above (a Long Rest refills every record). A record with `long_rests = n` (set by its feature after
  use: Greater Divine Intervention's 2d4) stays spent until n more Long Rests have finished.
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

**Before an attack resolves** (`reactions.interrupt`): an Attack action calls `reaction_offers` with
`{ kind = "attack_declared", attacker, target, entry, mode }` before anything is spent (not for a
Cleave or Light extra attack). Any offer pauses the action (`turn.pending = { interrupt = { actor,
action }, offers }`); after the last answer the action runs again with `reacted = true`. Your
`apply` may set `action.offer.retarget = <id>` to change the attack's target (Redirect Attack).
Spell code can use the same pause with `{ kind = "spell_cast", caster, spell, level, targets, point }`.

**Spell offers**: `spells.reaction_offers(ctx, event, list)` runs beside the features' at both
triggers. A spell offer is `{ reactor, kind = "reaction", spell, level, target }` (one without
`reactor` can't be answered and is left out); its choice is `{ kind = "cast", spell, level, target,
reaction = true }`, cast through `spells.cast_reaction`.

Reactions to an attack that hit, to damage and to a save still do not pause. Write them in
`attack_hit` (Shield-like: raise the target's AC by changing `hit`), `damage_taken` (Uncanny Dodge:
halve `parts`) or `save_result`, decided by the feature's own policy: check and spend
`me.res.reaction` yourself and emit an event saying the reaction was used. Spell code reacts to
damage and falls through `spells.react` (below, "Where the core calls spell code").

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

## Riders, stat-block actions and status fields (C)

**Riders** (`attack.apply_riders(ctx, attacker, target, riders, dealt, save, cause)`; weapon hits,
save actions and stat-block actions call it). A rider list in data:

| kind | fields |
|---|---|
| `condition` | `condition`, `max_size`, `escape_dc` (a grapple's escape DC); how long: `ends` = `"end_of_target_next_turn"`, `"start_of_target_next_turn"`, `"end_of_source_next_turn"`, `"start_of_source_next_turn"`, `"repeat_save"` (the save that applied it is repeated at the end of each of the target's turns), `"grapple"` (until the attacker's grapple on the target ends: instance `with_grapple = <id>`; skipped, event `rider_skipped`, when there is no such grapple), `"action_reused"` (until the attacker uses the same stat-block action again: instance `reused_by`); a `grappled` rider from a reach attack holds at that reach (instance `reach`); `rounds` or `minutes` (until the start of the source's turn that many rounds on); `ends_on_damage`; `ends_on_source` (kept on the instance) |
| `save` | `ability`, `dc`, `fail` (riders on a failure), `fail_by` + `fail_by_riders` (instead of `fail` when the save misses by that much), `repeat_save = { ability, dc, fail }` (at the end of the target's next turn: a success ends the effect, a failure replaces it with `fail`), `not_creature_type`, `not_species`, `humanoid_only` |
| `reduce_max_hp` | the Hit Point maximum drops by the damage dealt |
| `attach` | `drain` (damage parts at the start of the attacher's turns), `covers` (a condition on the target while attached), `max_size`, `needs = "advantage"`; see `attack.attach` |
| `push`, `pull` | `feet`, `max_size`: straight away from (or toward) the attacker (`attack.push(ctx, from, target, feet, pull)`) |
| `exhaustion` | `levels` (default 1) |
| status riders | a status named after the kind, lasting as `condition` riders do (`ends`, `rounds`, `minutes`): `no_reactions`, `speed_halved`, `speed_zero`, `speed_reduced` (`feet`), `one_action_or_bonus_action`, `one_action_or_move`, `no_bonus_action_or_reaction`, `ac_penalty` (`amount`), `concentration_disadvantage`, `strength_tests_disadvantage`, `damage_reduction` (`dice`), `d20_penalty` (`dice`), `disadvantage_next_attack`, `grant_advantage`; each sets the status fields below |

Any other kind emits `rider_not_modelled { who, target, rider, cause }`: nothing is dropped silently.

**Stat-block actions** (`rules/monster_actions.lua`): an `actions` entry with a `save` and either an
`area` (`origin = "self"`: Emanation on itself, Cone/Line/Cube aimed `toward`; `origin = "point"`
within `area.range`) or a single-target `range`, plus `damage`, `half`, `riders`, `recharge` or
`per_day`, `bonus_action`. Offered as `{ kind = "monster_action", action, toward | point | target,
foes, allies, damage, damage_type }`; refusals `recharging`, `no_uses`, `no_action`,
`no_bonus_action`, `out_of_range`, `unseen_target`, `invalid_target`. Damage is rolled once for all
targets; event `monster_action { who, action, cost, area, targets, uses_left }`. Entries with a
`spell`, `move`, `attack` or `forms` field are left to feature code. More action fields: `excludes`
(a creature type the area skips: Disrupt Life), `push_feet` (a failed save pushes the target that
far straight away, before the riders), `push_feet_on_success` (a successful save pushes it:
Bulette Deadly Leap), `max_size` (only creatures that size or smaller), `second_failure` (a rider: the failed target repeats the save
at the end of its next turn, a second failure gives it), `auto_success_after = { minutes }` (riders
that repeat the save, and the second failure, end by themselves that long after the action). A
stat-block attack may carry `push_feet` (pushed on a hit: Hammer Throw) and `bloodied = { damage }`
(used while the attacker itself is Bloodied: swarms). `{ id, name, pull_ft }` pulls every creature the
monster Grapples that far straight toward it (Roper Reel; offered with `targets`, refused with
`no_grappled_creature`). An action id in `multiattack.also` is used once per turn as part of the
Multiattack (cost `"multiattack"`: it starts the Multiattack with the Action if needed; refused
`already_used`). One in `multiattack.replace_one` replaces one attack of a Multiattack in progress,
or starts it with one attack fewer (cost `"replace_one"`, `turn.replaced`; refused
`already_replaced`). `multiattack_uses = n`: the Multiattack is n uses of the action (cost
`"multiattack_uses"`; the first takes the Action and leaves no attacks, `turn.action_uses = { id,
left }`: Planetar Holy Burst). `{ id, name, per_day, sequence = { action ids } }` runs the next
action of the list on each use (from the first again after a Long Rest; offered as `action = <the
sequence id>` with the step's `name`, event `monster_action { action = <step>, sequence }`; a
listed action is not offered alone and refused `part_of_sequence`: the Sphinx of Valor's Roar).
`enemies_only` (only the actor's foes in the area: "each enemy"), `requires_trait` (refused
`missing_trait` without it: Entangling Rope's Magic Rope), `target_condition = { conditions }`
(the target has one of them, implied ones included; refused `target_lacks_condition`: Vampire
Bite), `kills_at_or_below = hp` (a failed save kills a target with that many Hit Points or fewer,
event `died { reason = <action> }`, instead of the damage: Slaying Bow), `drain_type` (the target's
Hit Point maximum drops by the damage of that type it took and the actor regains as much),
`teleport_feet` (`point` is the actor's destination, an unoccupied space it sees within that many
feet, refused `occupied`; it teleports there, event `teleport`, then the area, from `origin =
"self"`, is around it: Radiant Teleport). A condition rider with `ends = "action_reused"` lasts
until the actor uses that action again (instance `reused_by = <action>`, removed with reason
`action_reused`); `ends_on_source = { "dead" | "incapacitated" }` on any condition rider is kept on
the instance (`conditions.source_ended`). An action marked `needs = "<what the core lacks>"` is
known data the core does not run yet: neither offered nor reported (Djinni Create Whirlwind
`moving_concentration_zone`, Kraken Toxic Ink `move_after_legendary_action`). An action of these
shapes with any other field is never run: at spawn `stats.monster` reports it as a data failure
(`data_slice_failed`, file `data/monsters.lua:<kind>.<action>`; `monster_actions.unknown_fields(entry)`). Spell tokens (`info.token`: Spiritual Weapon)
can't be targeted, occupy no space, are in no area and are not in the fight (`outcome.in_fight`,
which also leaves out a `banished` creature).

**Status fields the core reads** (any status instance, whatever its name):
- `resistance = { damage types }`: Resistance while it lasts (Protection from Energy);
  `damage.status_resistance(view)`.
- `heavily_obscured = true` with `squares` (an area template's) or `col`, `row`, `radius`: the
  creatures there can't see or be seen (Fog Cloud, Darkness, Stinking Cloud; `rules/sight.lua`).
- `resisting` with `reduce = { count, sides }` and `damage_type`: the Resistance cantrip's die.
- `no_reactions = true`: no Reactions, so no Opportunity Attacks (Shocking Grasp);
  `no_healing = true`: healing is refused, event `heal_refused { reason = "no_healing" }` (Chill
  Touch). `conditions.any_instance(view, field)` says whether any instance has a field;
  `conditions.instances_with(view, field)` lists them.
- `one_thing = true`: on its turn the creature can move, take an action or take a Bonus Action,
  only one; the first one used removes the other two (event `one_thing_used { who, used, lost,
  action_kind }`; Cunning Strike's Daze, Abjure Foes).
- `ends_on_source = { "incapacitated", "dead" }` (either or both): the instance ends when its
  source is Incapacitated or dies (Turn Undead); `conditions.source_ended(ctx, id, why)`.
- `attacks_made = "advantage" | "disadvantage"` on the attacker, `attacks_against = ...` on the
  target (`against_by = <id>`: only that attacker's rolls); `once = true` removes the instance after
  the next such roll (`attack.marks(attacker, target)` lists them).
- `disadvantage_ability = "str"`: Disadvantage on that ability's checks and saves (and attack
  rolls made with it). `d20_penalty = { count, sides }`: the die is subtracted from every D20 Test
  (`saves.d20_penalty(view)`; events show `d20_penalty`).
- `speed_zero`, `speed_halved`, `speed_penalty = feet` (after the `speed` hook); `fly_speed = feet`.
- `one_thing` may also be a list, `{ "action", "bonus_action" }` or `{ "action", "movement_ft" }`:
  only those are limited. `no_bonus_action = true`: no Bonus Action on its turns.
- `no_opportunity_attacks = true`: no Opportunity Attacks, other reactions still allowed (Addle).
- `ac_penalty = n` (lower AC), `concentration_disadvantage = true` (Concentration saves),
  `damage_penalty = { count, sides }` (the die is taken off its weapon damage).
- Zone statuses (G's `rules/zones.lua`) add `blocks_sight`, `half_cover`, `three_quarters_cover`,
  `total_cover` and `move_multiplier` (feet of movement per foot), read by sight, cover and
  movement. Senses: `Stats.senses.blindsight`, `truesight` (`sight.can_see`).
- A status of the same id as a feature carries its hooks, offers, apply and aura while it lasts
  (`status = true` on the definition; every definition in `rules/spells/` is one).
- `base_ac = { base, ability, unarmored }`: another base AC calculation, used when higher (Mage
  Armor `{ base = 13, ability = "dex", unarmored = true }`: not while wearing armor; a shield still
  adds +2). `ac_floor = n`: the AC can't be less than n before cover (Barkskin 17).
  `attack.armor_class(view, cover)`.

**Worn armor**: `Stats.armor` is the worn armor's category, `"light"`, `"medium"` or `"heavy"`, or
false (a build's `armor`, E's data; a stat block's `gear.armor`). Rage, Unarmored Defense and
Unarmored Movement read it.

**Dragging and swimming** (`rules/movement.lua`): a move `{ kind = "move", path, drag = { ids } }`
drags creatures the mover Grapples (refused with `not_grappled_by_you` otherwise); `legal_actions`
offers each reachable path again with `drag` when it is affordable. Each step costs double unless
every dragged creature is Tiny or two or more sizes smaller (`movement.drag_costs`); `Stats.drag_free
= true` (Fast Wrestler's build) waives it for creatures the mover's size or smaller. A dragged
creature moves by the mover's step (else into the square it left, staying within 5 ft; events
`dragged`, `drag_stopped`); it provokes no Opportunity Attack, and leaving its own reach provokes
none from it. The `move` event lists `dragged`. Water (`grid.water(ctx, col, row)`: the host's
`host.grid.water(col, row) -> bool` when it exists, else the encounter's `water = { { col, row } }`)
costs 5 extra feet per square (10 in Difficult Terrain) unless the mover has `Stats.swim` or flies
(`movement.swim_cost`).

**Legendary Actions** (`rules/legendary.lua`): stat block `legendary = { uses, uses_in_lair,
actions = { { id, name, cost, attack = <attack id> | uses_action = <action id> | own save fields } }
}`. Uses are `Resources.uses.legendary_actions` (recharge `"turn"`: full at the start of its turn;
`uses_in_lair` when the encounter entry says `in_lair = true`). After another creature's turn ends,
`turn.pending = { between_turns = <id>, offers = { { reactor, kind = "legendary" } } }`, one offer
per monster with an option, in initiative order (event `legendary_window`). Its choices are
`{ kind = "legendary", legendary, cost, target | toward | point, ... }` or a decline (event
`legendary_action { who, legendary, cost, uses_left }`); the next turn starts after the last answer.

**Monster spellcasting**: a stat block's `spellcasting = { ability, dc, attack, at_will = { ids or
{ id, level } }, per_day = { { uses, spells = { ids } } } }` becomes `Stats.spellcasting = { ability,
modifier, attack, dc, cantrips, prepared, at_will, by_spell, slots_max = {}, per_day, missing }`.
`dc` and `attack` default to 8 + mod + PB and mod + PB. Every spell gets
`by_spell[id] = { ability, modifier, attack, dc, level, at_will = true | free_use = "spell_<id>" }`;
each X/Day spell has its own pool `Resources.uses["spell_<id>"]` (recharge `"long"`). Monsters have
no slots: they cast with `{ kind = "cast", spell, free = true }` (rules/spells.lua free casts). A
listed spell with no data in `data/spells/` is in `missing` and not offered.

**Stat-block attack fields**: `bloodied_damage` (parts used instead of `damage` against a target at
half its Hit Points or fewer: Blood Hawk). `charge = { move_ft, damage | extra_damage, riders }` applies when the
distance to the target closed by at least `move_ft` since the turn's start square
(`Resources.turn.start`; event `charge`). Traits `agile` and `flyby` (Stats.features): moving out
of reach provokes no Opportunity Attack (flight is not modelled, so Flyby always applies).

**Weapons**: the Proficiency Bonus is added only for a weapon the class is trained in
(`data/training.lua`, `stats.weapon_proficient(class, id)`); a hero's Two-Handed weapon is refused
with a shield (`two_handed_shield`); a Loading weapon fires once per Attack action (`loading`);
Total Cover refuses an attack (`total_cover`), not seeing the target gives Disadvantage only. A
stat block's attack bonus is final: the Heavy penalty (`attack.heavy_ability`) is for heroes only.

## Where the core calls spell code

- After a melee weapon attack or Unarmed Strike hits and its damage is dealt:
  `spells.open_hit_window(ctx, attacker, target)` (smites).
- At the end of `damage.apply`, when damage was taken: `spells.react(ctx, { kind = "damaged",
  target, source, amount })` (Hellish Rebuke).
- In `movement.fall`, before the damage: `spells.react(ctx, { kind = "falling", target, feet })`.
  Code that sets `event.soft_landing = true` means no damage and no Prone (Feather Fall); the `fell`
  event carries `soft_landing`.
- Reaction offers: `spells.reaction_offers` beside the features' (see Reactions).
- `damage.die` records `died_round = turn.round` in the `dead` instance (Revivify's window).
- `rules.spawn(entry, side)` makes one combatant entity (no initiative): `entry = { id, col, row,
  name, kind, in_lair, hp, ac, summoner, spell }` for a creature, or a hero's sheet/class fields.
  The caller registers it in the rules index and the turn order (`rules/summons.lua`).

## Where the core still decides inline

These still live in the core modules until their owner moves them onto hooks: Bless, Bane,
Guidance, Hunter's Mark, Resistance, Sanctuary, Shield, Spirit Guardians and the other spells
(`rules/spells.lua`, F's); Potent Cantrip and Disciple of Life (`rules/spells.lua`, E's); Undead
Fortitude, Regeneration, Pack Tactics, Nimble Escape and Multiattack (monster traits, F's);
Weapon Mastery properties, Light and Nick, Cleave (core weapon rules, C's).

## Spell engines (G)

Owner: agent G (`rules/spells.lua`, `rules/zones.lua`, `rules/summons.lua`). Spells reach all of this
from their data and effect code (`rules/spells/<slice>.lua`, merged by `rules/spells/all.lua`).

### Effect code by id (R3)

A spell with a def in `rules/spells/all.lua` always resolves through it (`kind_of` = `"custom"`),
whatever else its data says. A spell whose data says `custom = true` and that has no def yet is
refused (`unsupported_spell`, nothing spent): flag every spell whose data alone would resolve wrongly.

```lua
M.my_spell = {
  target = "creatures" | "point" | "area" | "self",   -- the engine's check of the cast action
  count = function(caster, spell, slot) end,    -- target picks (repeats allowed: Eldritch Blast); default spell.targets + upcast
  area = { shape = "sphere", size = 30, origin = "point" },  -- target "area": the area (default spell.area)
  max_targets = 6,                              -- target "area": `action.targets` picks inside it
  plan = function(ctx, caster, spell, slot, action) return plan or nil, reason end,  -- replaces the check
  resolve = function(ctx, caster, spell, slot, plan) end,    -- after the cast is paid; plan.targets, .point, .area, .inside
  options = function(ctx, caster, spell, slot) return { cast actions } end,
  intercept = function(ctx, reactor, event, slot) return stopped end,   -- Counterspell
  react = function(ctx, reactor, event, slot) return cast end,          -- Hellish Rebuke, Feather Fall
  reaction_offers = function(event, list, view, slot) end,
  zone_trigger = function(ctx, rec, target, why, result) end,           -- after a zone of this spell hit `target`
}
```

Helpers for effect code (`local spells = require("rules.spells")`): `spell_attack(ctx, caster, target,
spell_id, spell, slot, from)` (attack, damage, on-hit effects), `spell_attack_roll(ctx, caster, target,
spell_id, spell, from)` (the roll only: `result.hit`, `result.critical`), `save_against(ctx, caster,
target, spell_id, spell, rolled, cover, plan)`, `spell_save(ctx, caster, target, spell_id, ability,
opts)`, `deal(ctx, caster, target, spell_id, parts, { slot, critical, half })`, `heal(ctx, caster, target,
spell_id, slot)`, `roll_damage(ctx, caster, spell_id, spell, slot, parts, multiplier)`,
`damage_parts(caster, spell, slot)`, `apply_effects(ctx, caster, target, spell_id, effects, plan)`,
`halved(rolled)`, `casting_of`, `dc_of(ctx, caster, spell_id)`, `upcast(spell, field, slot)`,
`reach_of(spell, caster, ctx)`, `valid_target(ctx, caster, spell, target)`, `target_count(ctx, spell, slot)`,
`revive(ctx, target, hit_points, source)`, `def_of(spell)`, `cast_mods(ctx)`.

New spell data fields: `custom` (needs a def), `persist` (a zone, below), `after_hit` (a smite),
`revive = rounds` (a dead target is legal within that many rounds), `range = "self"` or `target =
"caster"` (cast on the caster with no `allies` flag), an `area` with no `save` (damage, `on_fail`
effects and `effect` land on each creature).

### Casting for features

`spells.cast(ctx, caster, action, how)`; `how` = `{ no_slot = true, level = n }` (no slot spent: Divine
Intervention), `no_cost = true` (the feature already paid the action), `ignore_known = true`,
`reaction = true`. `spells.cast_reaction(ctx, caster, spell_id, fields)` casts a Reaction spell.
Free casts: `action.free = true` uses the sheet's `by_spell[id].free_use` pool (one pool per spell:
Signature Spells) or `by_spell[id].at_will = true` (Spell Mastery: no limit). `spells.open_hit_window(ctx,
attacker, target)` (C calls it after a melee weapon hit's damage) lets the attacker cast a spell flagged
`after_hit` as a Bonus Action on that target this turn; the cast sees `plan.hit_target`.

### Hooks (listed in `features.HOOKS`)

Run through `features.run(hook, rules_ctx, ctx, { caster })`, for the caster's features only.

| Hook | Runs | Context |
|---|---|---|
| `cast_options` `(ctx, me, params, rules_ctx)` | before a cast is planned | read: `caster`, `spell`, `spell_data`, `slot`, `action`, `how`. *May change:* `cost` (`"bonus_action"`: Quickened), `reach` (feet: Distant), `extra_targets` (Twinned), `dc_bonus` (Innate Sorcery), `duration_rounds` (Extended), `max_damage` (Overchannel), `careful` (set of target ids that auto-succeed, no damage), `disadvantage` (set of target ids: Heightened), `subtle`, `refuse` (a reason: refused, nothing spent), `notes` (ids shown in `spell_cast.options`), `data` (free table), `commit` (functions run once the cast is paid: spend Sorcery Points there, never in the hook) |
| `spell_damage` | once per spell damage roll (once for all targets of a save or area spell; once per attack roll) | read: `caster`, `spell`, `spell_data`, `slot`, `parts`, `critical`, `mods` (the cast's options, `mods.data` is yours). *May change:* `rolled` (list of `{ type, sides, faces, bonus, total }`: reroll dice, add a bonus: Empowered Spell, Agonizing Blast, Elemental Affinity) |
| `spell_resolved` | after the spell's effect | `caster`, `spell`, `slot`, `plan`, `mods` (Blessed Healer, Potent Spellcasting) |
| `spell_hit` | after each spell attack beam that hits (damage and on-hit effects done) | `caster`, `target`, `spell`, `spell_data`, `slot`, `beam` (1-based), `critical` (Repelling Blast pushes per hit; needs the name in `features.HOOKS`) |

### Zones (`rules/zones.lua`)

A zone is the status `zone_<spell id>` on its caster (so Concentration and the duration end it, and
`rules/sight.lua` reads `heavily_obscured` and `squares` from it). A spell makes one from its data:

```lua
persist = { follows = "caster",            -- an Emanation that moves with its caster
            drift = { ft = 10 },           -- moves away from the caster at the start of the caster's turn
            difficult = true, blocks = true, heavily_obscured = true,
            triggers = { enter = true, turn_start = true, turn_end = true, per_5ft = true },
            once_per_turn = false,         -- default true: a creature is affected once per turn by one zone
            affects = "hostile" | "allies" | "all",   -- default hostile
            on_cast = true,                -- the creatures inside are affected at the cast too
            parts = { { dice = { 2, 4 }, type = "piercing" } },   -- default spell.damage
            save = { ability = "con", half = true },              -- default spell.save
            effects = { ... } }                                   -- default spell.on_fail
```

The shape is the spell's `area` (a Line or Cone at a point also takes `toward` in the cast action: walls).
Effect code may call `zones.create(ctx, caster, spell, slot, plan, persist)`. API: `zones.all(ctx)`
(`{ holder, name, instance, set }`), `zones.trigger`, `zones.move(ctx, rec, origin, toward)`,
`zones.occupants(ctx, rec)`, `zones.step_cost`. Movement and turns call it through
`spells.guardian_cost`, `guardian_entered`, `guardian_turn_end` and `follow_command` (no other module).
A `blocks` zone costs `zones.BLOCKED` feet to enter (nobody can). Disclosed: a `difficult` zone adds 5 ft
unless the level already makes the square difficult; walls block movement only (not sight or cover).

### Summons (`rules/summons.lua`)

`summons.create(ctx, caster, { kind = <monster id>, count, at = { col, row }, spell, concentration,
rounds, overrides = { hp, ac, name } })` adds creatures on the caster's side on the nearest free squares,
turn order right after the caster (2024 initiative), with the status `summoned`. They end with the
caster's Concentration or after `rounds` of its turns (`summons.sweep`, called at every turn start and
end; "summon_ended" event, they die with reason `spell_ended`). `summons.of(ctx, caster, spell)`,
`summons.dismiss(ctx, view, reason)`. Events: `summoned`, `summon_ended`.

### Other

`spells.intercept` asks each other creature's `intercept` code before a cast is paid (Counterspell: the
spell fails, the slot is kept, the action is spent; event `spell_countered`; the event table is `{ kind =
"spell_cast", caster, spell, level, cast, components, point }`). `spells.react(ctx, event)` asks each
creature's `react` code about an event (`{ kind = "damaged", target, source, amount }`, `{ kind =
"falling", ... }`): C's code calls it.

### Shapes and extra turns

`rules/forms.lua`: `forms.assume(ctx, view, monster_kind, { spell, source, concentration, rounds, keep = {
"features" }, hit_points })` swaps the Stats and size for the stat block's, with its Hit Points as
Temporary Hit Points (original in `Resources.form`, status `shapechanged`); `forms.revert(ctx, view,
reason)`; `forms.sweep(ctx)` (called at every turn start and end) reverts when the status is gone
(Concentration, duration) or the form's Temporary Hit Points are used up. Wild Shape can call it with
`keep = { "features" }`. `spells.extra_turns(ctx, caster, count)` gives the caster `count` more turns in a row
right after the current one (Time Stop; the spell rolls 1d4 + 1 and ends itself when it affects another).

### Walls, banishment, ending effects, teleports (G, wave 2)
- Wall shapes: a `persist` zone with `shell = true` keeps only the band at the edge of its Sphere
  (ring/dome); `panel = { hp, ac, squares_per, immune }` splits a wall into 10-ft panels with Hit Points
  (`zones.damage_wall(ctx, rec, square, amount, type)` returns the Hit Points left; a broken panel is a
  gap). `blocks = true` stops movement, `blocks_effects = true` stops spells aimed through it
  (`blocked_by_wall`), `blocks_sight = true` is read by `zones.blocks_line(ctx, fc, fr, tc, tr, field)`.
- `silence = true` refuses Verbal spells cast from inside (`silenced`); `antimagic = true` refuses every
  cast from or into it (`antimagic_field`). `area.creature_types` filters an area; a save's
  `disadvantage_types = { "construct" }` gives those creatures Disadvantage.
- `rules/banish.lua`: `banish.send(ctx, view, { spell, source, rounds, concentration })` puts a creature
  off the grid (status `banished`, home square kept in `Resources.banished`); `banish.recall(ctx, view,
  why)` returns it to its square or the nearest free one; `banish.away(view)` is true while it is gone;
  `banish.sweep` runs from `spells.sweep`. A banished creature's turn passes at once.
- `spells.on_end(ctx, caster, spell_id, record, { concentration, rounds })` runs the def's
  `on_end(ctx, caster, record)` when the spell ends (Delayed Blast Fireball).
- `spells.place(ctx, view, point, source)` teleports to an open free square; `spells.move_zone` handles
  `{ kind = "cast", spell, move = true, point }` for a zone with `persist.move = { cost, ft }`.
- `spells.duration_ends`, `spells.target_list`, `spells.dry_run(ctx, caster, id, slot, action)` (checks a
  cast, spends nothing), `spells.cancel_extra_turns`, `spells.break_time_stop(ctx, caster_id, why)`.

### Wave 3 (G): zone and summon additions
- `persist.include_origin = true` keeps the caster's own square in a `follows` emanation (Antimagic Field refuses its caster's casts). `persist.blocks_types` / `blocks_except_types` limit which creature types a `blocks` zone stops (Antilife Shell).
- `persist.move = { cost, ft, ram = true }`: a moved zone stops at the first creature's space and that creature saves at once (`zones.ram_path`, `zones.ram`). Flaming Sphere is a 5-ft sphere (zone size 5: the squares within 5 ft).
- `def.area_forms = { ring = <area>, ... }` with `action.form` picks the area at cast time (`plan.area_form`); Blade Barrier `form = "ring"` uses `persist.shell`.
- `spell.upcast.parts = { 1, 2 }` lists the damage parts that gain `upcast.dice` (default: the first only).
- Data buffs copy `condition_immunity`, `resistance`, `ac_floor`, `base_ac` onto the status.
- `summons.create` spec adds `slot`, `form`, `damage_type`: a stat block with a `summon` block (data/monsters/summons.lua) gets AC/HP/Multiattack/Fly by slot, the form's fields, "spell_attack"/"spell_dc" and add_level/add_modifier/upcast_dice/"chosen" resolved from the caster. `forms.assume` refuses them (`not_a_shape`).
- Spell tokens: a monster entry with `token = {}` (no HP, `info.token`) is not targetable (`not_targetable`), occupies no turn, and is commanded with `{ kind = "cast", spell, token_command = true, target }`; the spell data says `token = { cost = "bonus_action", move = 20 }`; it makes the spell's own attack from the square it moves to.
- Counterspell is an offer: `spell_cast` events (`{ caster, spell, level, components, point }`) go through `reactions.interrupt` from `spells.cast` (plain casts only); the offer is `{ reactor, kind = "reaction", spell = "counterspell", level, target, against }`. A failed save sets `Resources.countered`; the resumed cast then fails, spends the action and no slot.
- Token variants: the monster entry's `token = { targetable = true, ac, hp = n | "caster_max" }` makes an object that can be attacked and destroyed (Arcane Hand) but takes no turn; the spell's `token.move` is feet, `{ speed_multiple = n }` times the caster's Speed, or absent (the token attacks from where it stands).
- A token spell with `token = { cost = "none" }` is never commanded (Conjure Elemental's spirit stays where it appears and acts only through its own trigger): a `token_command` cast is refused with `token_not_commanded` and charges nothing.
- Token commands (`spells.command_token`, `token_command_plan`): refused the turn the token was made (`token_made_this_turn`); the token moves to the free square beside the target that costs it the least; `token = { strike = false }` is a move only, to `action.point` (Faithful Hound, Mislead). A def may add `token_command(ctx, caster, spell, slot, plan, action)` (it gets `action.option`) to replace the spell attack; it returns false for the default. A cast can command its own new token with `opts.free`. `spells.options` lists one `{ kind = "cast", token_command = true, target }` per reachable target. A token appears exactly where the cast puts it (no free-square search); a destroyed targetable token ends its spell's Concentration at the next sweep.
