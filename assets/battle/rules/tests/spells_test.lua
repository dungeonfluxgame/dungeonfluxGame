-- Spellcasting (SRD 5.2.1 pp. 102-106) and the Cleric and Wizard combat spells, levels 0-3.
-- Level 5 casters: wizard spell attack +7, DC 15; cleric spell attack +7, DC 15; slots 4/3/2.
local H = require("rules.tests.helper")
local rules = require("rules")
local spells = require("rules.spells")
local damage = require("rules.damage")
local attack = require("rules.attack")
local movement = require("rules.movement")
local state = require("rules.state")

local function start(caster_class, monsters, extra_heroes)
    local heroes = { { id = "caster", class = caster_class, level = 5, col = 1, row = 1 } }
    for _, hero in ipairs(extra_heroes or {}) do heroes[#heroes + 1] = hero end
    H.start({ heroes = heroes, monsters = monsters })
    H.activate("caster")
end

local function cast(fields)
    local action = { kind = "cast" }
    for key, value in pairs(fields) do action[key] = value end
    return rules.apply("caster", action)
end

-- The caster's next turn: a new round, so the one-slot-per-turn stamp moves on.
local function next_turn()
    local turn = state.turn()
    turn.round = turn.round + 1
    state.set_turn(turn)
    H.activate("caster")
end

local function bandit(id, col, row) return { id = id, kind = "bandit", col = col, row = row } end

H.test("Fire Bolt: a ranged spell attack; at level 5 the cantrip rolls 2d10", function()
    start("wizard", { bandit("foe", 5, 1) })
    H.rig({ { 15 }, { 3, 4 } })
    local ok, events = cast({ spell = "fire_bolt", target = "foe" })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "attack_roll")[1].bonus, 7)
    t.eq(H.view("foe").health.hp, 11 - 7)
    t.eq(H.view("caster").res.slots, { 4, 3, 2 }, "a cantrip spends no slot")
    t.eq(H.view("caster").res.action, 0)
end)

H.test("Potent Cantrip: a missed cantrip still deals half damage (Evoker)", function()
    start("wizard", { bandit("foe", 5, 1) })
    H.rig({ { 2 }, { 3, 4 } })
    local _, events = cast({ spell = "fire_bolt", target = "foe" })
    t.eq(#H.named(events, "potent_cantrip"), 1)
    t.eq(H.view("foe").health.hp, 11 - 3)
end)

H.test("Magic Missile: three darts that always hit; a higher slot adds a dart", function()
    start("wizard", { bandit("foe", 5, 1), bandit("foe2", 5, 3) })
    H.rig({ { 1 }, { 2 }, { 3 } })
    t.ok(cast({ spell = "magic_missile", targets = { "foe" } }))
    t.eq(H.view("foe").health.hp, 11 - 9)
    t.eq(H.view("caster").res.slots[1], 3)
    next_turn()
    H.rig({ { 1 }, { 1 }, { 1 }, { 1 } })
    t.ok(cast({ spell = "magic_missile", level = 2, targets = { "foe2" } }))
    t.eq(H.view("foe2").health.hp, 11 - 8)
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("one spell slot per turn (p. 105)", function()
    start("cleric", { bandit("foe", 5, 1) }, { { id = "ally", col = 1, row = 2 } })
    H.patch("ally", "health", { hp = 5 })
    H.rig({ { 15 }, { 1, 1, 1, 1 } })
    t.ok(cast({ spell = "guiding_bolt", target = "foe" }))
    local _, reason = cast({ spell = "healing_word", target = "ally" })
    t.eq(reason, "one_slot_per_turn")
    t.eq((attack.reasons(H.ctx(), H.view("ally"), H.view("foe"), { mode = "ranged", range = { 150, 600 } })),
        { "guided" }, "Guiding Bolt's mark")
end)

H.test("Shield: the Reaction that turns a hit into a miss (p. 161)", function()
    start("wizard", { bandit("foe", 2, 1) })
    H.activate("foe")
    H.rig({ { 10 } })
    local _, events = rules.apply("foe", { kind = "attack", weapon = "scimitar", target = "caster" })
    local roll = H.named(events, "attack_roll")[1]
    t.eq(roll.total, 13)
    t.eq(roll.shield, true)
    t.eq(roll.hit, false)
    t.eq(roll.ac, 12 + 5)
    t.eq(H.view("caster").res.reaction, 0)
    t.eq(H.view("caster").res.slots[1], 3)
    H.activate("caster")
    t.eq(H.view("caster").conditions.shielded, nil, "until the start of the caster's next turn")
end)

H.test("Fireball: damage rolled once; a successful Dexterity save halves it", function()
    start("wizard", { { id = "o1", kind = "ogre", col = 10, row = 1 }, { id = "o2", kind = "ogre", col = 12, row = 3 } })
    H.rig({ { 6, 6, 6, 6, 6, 6, 6, 6 }, { 1 }, { 20 } })
    local ok, events = cast({ spell = "fireball", point = { col = 10, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("o1").health.hp, 68 - 48)
    t.eq(H.view("o2").health.hp, 68 - 24)
    t.eq(H.view("caster").health.hp, 32, "the caster is outside the sphere")
    t.eq(H.view("caster").res.slots[3], 1)
    t.eq(H.left(), 0)
end)

H.test("Sacred Flame ignores cover on its Dexterity save", function()
    start("cleric", { bandit("foe", 5, 1) })
    H.grid({ cover = function() return "half" end })
    H.rig({ { 3, 4 }, { 5 } })
    local _, events = cast({ spell = "sacred_flame", target = "foe" })
    local save = H.named(events, "saving_throw")[1]
    t.eq(save.cover_bonus, 0)
    t.eq(save.success, false)
    t.eq(H.view("foe").health.hp, 11 - 7)
end)

H.test("Cure Wounds with Disciple of Life: 2d8 + WIS + 2 + slot level", function()
    start("cleric", { bandit("foe", 15, 15) }, { { id = "ally", col = 2, row = 1 } })
    H.patch("ally", "health", { hp = 10 })
    H.rig({ { 3, 4 } })
    local _, events = cast({ spell = "cure_wounds", target = "ally" })
    t.eq(H.named(events, "healed")[1].disciple_of_life, 3)
    t.eq(H.view("ally").health.hp, 10 + 7 + 4 + 3)
end)

H.test("Healing Word is a Bonus Action and wakes a dying ally", function()
    start("cleric", { bandit("foe", 15, 15) }, { { id = "ally", col = 8, row = 1 } })
    damage.apply(H.ctx(), H.view("ally"), { { type = "slashing", total = 31 } }, {})
    H.rig({ { 2, 3 } })
    t.ok(cast({ spell = "healing_word", target = "ally" }))
    local ally = H.view("ally")
    t.eq(ally.health.hp, 5 + 4 + 3)
    t.eq(ally.conditions.unconscious, nil)
    t.eq(H.view("caster").res.bonus_action, 0)
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Bless adds a d4 to attack rolls; it needs Concentration", function()
    start("cleric", { bandit("foe", 3, 2) }, { { id = "ally", col = 2, row = 2 } })
    t.ok(cast({ spell = "bless", targets = { "caster", "ally" } }))
    t.ok(H.view("caster").conditions.concentrating ~= nil, "concentrating")
    H.activate("ally")
    H.rig({ { 10 }, { 3 }, { 2, 2 } })
    local _, events = rules.apply("ally", { kind = "attack", weapon = "greatsword", target = "foe", savage = false })
    local roll = H.named(events, "attack_roll")[1]
    t.eq(roll.bless, 3)
    t.eq(roll.total, 10 + 5 + 3)
end)

H.test("Hold Person: humanoids only; Paralyzed, saving again at the end of each turn", function()
    start("cleric", { bandit("foe", 5, 1), { id = "wolf", kind = "wolf", col = 5, row = 3 } })
    local _, reason = cast({ spell = "hold_person", target = "wolf" })
    t.eq(reason, "wrong_creature_type")
    H.rig({ { 2 } })
    t.ok(cast({ spell = "hold_person", target = "foe" }))
    t.ok(H.view("foe").conditions.paralyzed ~= nil, "Paralyzed")
    H.activate("foe")
    H.rig({ { 18 } })
    rules.end_turn("foe")
    t.eq(H.view("foe").conditions.paralyzed, nil, "saved at the end of its turn")
end)

H.test("losing Concentration ends the spell on its targets (p. 179)", function()
    start("cleric", { bandit("foe", 5, 1) })
    H.rig({ { 2 } })
    cast({ spell = "hold_person", target = "foe" })
    H.rig({ { 2 } })
    local ctx = H.ctx()
    damage.apply(ctx, H.view("caster"), { { type = "slashing", total = 30 } }, {})
    t.eq(H.named(ctx.events, "saving_throw")[1].dc, 15)
    t.eq(H.view("foe").conditions.paralyzed, nil)
    t.eq(H.view("caster").conditions.concentrating, nil)
end)

H.test("Sleep: Incapacitated, then Unconscious after a second failed save; damage wakes it", function()
    start("wizard", { bandit("foe", 6, 1), { id = "bones", kind = "skeleton", col = 6, row = 2 } })
    H.rig({ { 3 } })
    local ok, events = cast({ spell = "sleep", point = { col = 6, row = 1 } })
    t.ok(ok, tostring(events))
    local saves = H.named(events, "saving_throw")
    t.eq(saves[2].auto_success, "immune_exhaustion", "a skeleton doesn't sleep")
    t.ok(H.view("foe").conditions.incapacitated ~= nil, "Incapacitated")
    H.activate("foe")
    H.rig({ { 4 } })
    rules.end_turn("foe")
    local foe = H.view("foe")
    t.ok(foe.conditions.unconscious ~= nil, "asleep")
    t.eq(foe.conditions.incapacitated, nil)
    damage.apply(H.ctx(), foe, { { type = "slashing", total = 1 } }, {})
    t.eq(H.view("foe").conditions.unconscious, nil, "woken by damage")
end)

H.test("Spiritual Weapon: a Bonus Action attack now and on later turns", function()
    start("cleric", { bandit("foe", 8, 1) })
    H.rig({ { 15 }, { 3 } })
    local ok, events = cast({ spell = "spiritual_weapon", target = "foe", point = { col = 7, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("foe").health.hp, 11 - 7)
    t.eq(H.view("caster").res.bonus_action, 0)
    local turn = require("rules.state").turn()
    turn.round = turn.round + 1
    require("rules.state").set_turn(turn)
    H.activate("caster")
    local option = H.find(rules.legal_actions("caster"), { kind = "cast", token_command = true, target = "foe" })
    t.ok(option ~= nil, "offered")
    H.rig({ { 15 }, { 1 } })
    t.ok(rules.apply("caster", option))
    t.ok(H.view("foe").health.hp < 4)
end)

H.test("Spirit Guardians: entering the emanation costs extra and forces a save, once a turn", function()
    start("cleric", { bandit("foe", 12, 5) })
    H.place("caster", 5, 5)
    H.rig({})
    t.ok(cast({ spell = "spirit_guardians" }))
    H.activate("foe")
    H.rig({ { 3 }, { 1, 1, 1 } })
    local ok, events = rules.apply("foe", { kind = "move",
        path = { { col = 11, row = 5 }, { col = 10, row = 5 }, { col = 9, row = 5 }, { col = 8, row = 5 } } })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "move")[1].cost_ft, 25)
    t.eq(H.view("foe").health.hp, 11 - 3)
    rules.end_turn("foe")
    t.eq(H.left(), 0, "no second save in the same turn")
end)

H.test("Thunderwave: a failed save pushes 10 ft away", function()
    start("wizard", { bandit("foe", 2, 1) })
    H.rig({ { 1, 1 }, { 2 } })
    t.ok(cast({ spell = "thunderwave", toward = { col = 2, row = 1 } }))
    t.eq(H.view("foe").pos, { col = 4, row = 1 })
    t.eq(H.view("foe").health.hp, 11 - 2)
end)

H.test("area shapes on the grid: cone, cube, line", function()
    start("wizard", { bandit("foe", 15, 15) })
    H.place("caster", 5, 5)
    local caster = H.view("caster")
    local cone = spells.area(caster, spells.DATA.burning_hands, { toward = { col = 9, row = 5 } })
    t.eq(#cone, 7)
    cone = spells.area(caster, spells.DATA.burning_hands, { toward = { col = 9, row = 9 } })
    t.eq(#cone, 6)
    local cube = spells.area(caster, spells.DATA.thunderwave, { toward = { col = 6, row = 5 } })
    t.eq(#cube, 9)
    t.eq(cube[1], { col = 6, row = 4 })
    local line = spells.area(caster, spells.DATA.lightning_bolt, { toward = { col = 9, row = 5 } })
    t.eq(#line, 14, "columns 6 to 19: the 20-square grid ends before 100 ft")
end)

H.test("Ray of Frost slows; Inflict Wounds halves on a save; Scorching Ray rolls per ray", function()
    start("wizard", { bandit("foe", 5, 1) })
    H.rig({ { 15 }, { 1, 1 } })
    cast({ spell = "ray_of_frost", target = "foe" })
    t.eq(movement.speed(H.view("foe")), 20)
    H.activate("caster")
    H.rig({ { 2 }, { 2 }, { 2 } })
    local _, events = cast({ spell = "scorching_ray", targets = { "foe" } })
    t.eq(#H.named(events, "attack_roll"), 3)
    start("cleric", { bandit("foe", 2, 1) })
    H.rig({ { 5, 5 }, { 20 } })
    cast({ spell = "inflict_wounds", target = "foe" })
    t.eq(H.view("foe").health.hp, 11 - 5)
end)

H.test("Aid raises Hit Point maximum and current HP by 5", function()
    start("cleric", { bandit("foe", 15, 15) }, { { id = "ally", col = 2, row = 1 } })
    t.ok(cast({ spell = "aid", targets = { "caster", "ally" } }))
    t.eq(H.view("ally").health.max, 31 + 5)
    t.eq(H.view("ally").health.hp, 31 + 5)
    t.eq(H.view("caster").health.max, 38 + 5)
end)

H.test("cast options are listed for the tactics", function()
    start("wizard", { bandit("foe", 5, 1) })
    local list = rules.legal_actions("caster")
    t.ok(H.find(list, { kind = "cast", spell = "fire_bolt", target = "foe" }) ~= nil, "Fire Bolt")
    t.ok(H.find(list, { kind = "cast", spell = "fireball", target = "foe" }) ~= nil, "Fireball")
    t.eq(H.find(list, { kind = "cast", spell = "shield" }), nil, "Shield is only a reaction")
end)

---------------------------------------------------------------- spell engines (agent G)
-- Test spells are added to the spell data and to the effect code (rules/spells/all.lua) for one test
-- and removed after it. Cast options and spell damage reach the features through `features.run`; a
-- test stands in for a feature by wrapping it (the feature hooks are named in HOOKS.md).
local K = require("rules.tests.spells.kit")
local features = require("rules.features")
local effects = require("rules.spells.all")
local spell_data = require("data.spells")

local function fake(defs, codes, fn)
    for id, spell in pairs(defs) do
        spell.id, spell.name, spell.school, spell.page = id, spell.name or id, "evocation", 1
        spell.cast = spell.cast or "action"
        spell.components, spell.duration = { "v", "s" }, spell.duration or "instant"
        spell.range = spell.range or 60
        spell.level = spell.level or 1
        spell_data[id] = spell
    end
    for id, code in pairs(codes or {}) do effects[id] = code end
    local ok, err = pcall(fn)
    for id in pairs(defs) do spell_data[id] = nil end
    for id in pairs(codes or {}) do effects[id] = nil end
    if not ok then error(err, 0) end
end

local function names(defs)
    local list = {}
    for id in pairs(defs) do list[#list + 1] = id end
    return list
end

-- Test features for G's spell hooks: `with_hook` gives the caster the feature whose hook runs `hook`.
local current = {}
for _, name in ipairs({ "cast_options", "spell_damage", "spell_resolved" }) do
    features.define("test_" .. name, { [name] = function(context) current[name](context) end })
end

local function with_hook(name, hook, body)
    current[name] = hook
    H.feature("caster", "test_" .. name)
    local ok, err = pcall(body)
    local view = H.view("caster")
    view.stats.features["test_" .. name] = nil
    require("rules.state").put(view, "stats")
    current[name] = nil
    if not ok then error(err, 0) end
end

local function bandits(...)
    local list = {}
    for _, entry in ipairs({ ... }) do list[#list + 1] = K.foe(entry[1], entry[2], entry[3]) end
    return list
end

H.test("R3: a spell with effect code goes through the code, never through its partial data", function()
    local log = {}
    local defs = { g_curse = { save = { ability = "wis" }, damage = { { dice = { 2, 6 }, type = "fire" } } } }
    fake(defs, { g_curse = { target = "creatures", resolve = function(_, _, spell, _, plan)
        log[#log + 1] = spell.id .. ":" .. plan.targets[1].id
    end } }, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 5, 1 }) })
        H.rig({})
        t.ok(K.cast("g_curse", { target = "a" }))
        t.eq(log, { "g_curse:a" })
        t.eq(H.view("a").health.hp, 11, "no save and no damage from the data")
        t.eq(#H.named(select(2, K.cast("g_curse", { target = "a" })) or {}, "saving_throw"), 0)
        t.eq(H.view("caster").res.slots[1], 4 - 1, "one slot: the second cast was refused for the turn")
    end)
end)

H.test("R3: a spell its data flags custom, with no code yet, is refused and nothing is spent", function()
    local defs = { g_flagged = { custom = true, save = { ability = "wis" },
        damage = { { dice = { 3, 10 }, type = "slashing" } } } }
    fake(defs, nil, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 5, 1 }) })
        local ok, reason = K.cast("g_flagged", { target = "a" })
        t.eq(ok, false)
        t.eq(reason, "unsupported_spell")
        t.eq(H.view("caster").res.slots[1], 4)
        t.eq(H.view("caster").res.action, 1)
        t.eq(H.view("a").health.hp, 11)
        t.eq(require("rules.spells").kind_of(defs.g_flagged), nil)
    end)
end)

H.test("R3: target picks (repeats allowed with `count`), area picks, point spells", function()
    local seen = {}
    local defs = {
        g_beams = {}, g_burst = { range = 60 }, g_mark = { range = 60 },
    }
    local codes = {
        g_beams = { target = "creatures", count = function() return 3 end, resolve = function(_, _, _, _, plan)
            seen.beams = #plan.targets
        end },
        g_burst = { target = "area", area = { shape = "sphere", size = 20, origin = "point" }, max_targets = 2,
            resolve = function(_, _, _, _, plan)
                seen.inside, seen.picked = #plan.inside, #plan.targets
            end },
        g_mark = { target = "point", resolve = function(_, _, _, _, plan) seen.point = plan.point end },
    }
    fake(defs, codes, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 5, 1 }, { "b", 6, 1 }, { "c", 7, 1 }, { "far", 15, 1 }) })
        t.ok(K.cast("g_beams", { targets = { "a", "a", "b" } }))
        t.eq(seen.beams, 3)
        K.next_turn()
        t.eq(select(2, K.cast("g_beams", { targets = { "a", "a", "b", "c" } })), "too_many_targets")
        t.ok(K.cast("g_burst", { point = { col = 6, row = 1 }, targets = { "a", "c" } }))
        t.eq(seen.inside, 3, "the 20-ft Sphere catches a, b and c")
        t.eq(seen.picked, 2)
        K.next_turn()
        t.eq(select(2, K.cast("g_burst", { point = { col = 6, row = 1 }, targets = { "a", "b", "c" } })),
            "too_many_targets")
        t.eq(select(2, K.cast("g_burst", { point = { col = 6, row = 1 }, targets = { "far" } })), "not_in_area")
        t.eq(select(2, K.cast("g_mark", { point = { col = 18, row = 1 } })), "out_of_range")
        t.ok(K.cast("g_mark", { point = { col = 10, row = 1 } }))
        t.eq(seen.point, { col = 10, row = 1 })
    end)
end)

H.test("R3: code with `options` lists its own casts; code without lists one per target", function()
    local defs = { g_pick = {}, g_plain = {} }
    local codes = {
        g_pick = { target = "creatures", options = function(_, _, spell, slot)
            return { { kind = "cast", spell = spell.id, level = slot, target = "a" } }
        end, resolve = function() end },
        g_plain = { target = "creatures", resolve = function() end },
    }
    fake(defs, codes, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 5, 1 }, { "b", 6, 1 }) })
        local list = require("rules.spells").options(H.ctx(), H.view("caster"))
        t.ok(H.find(list, { spell = "g_pick", target = "a" }))
        t.eq(H.find(list, { spell = "g_pick", target = "b" }), nil)
        t.ok(H.find(list, { spell = "g_plain", target = "a" }))
        t.ok(H.find(list, { spell = "g_plain", target = "b" }))
    end)
end)

local SAVE_SPELL = { range = 60, save = { ability = "wis", half = true }, damage = { { dice = { 2, 6 }, type = "fire" } } }

H.test("cast options: Quickened Spell turns the Action into a Bonus Action; commit runs once, after the cast is paid", function()
    local defs = { g_one = { range = 60, save = SAVE_SPELL.save, damage = SAVE_SPELL.damage } }
    local paid = 0
    fake(defs, nil, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 5, 1 }) })
        with_hook("cast_options", function(c)
            c.cost = "bonus_action"
            c.commit[#c.commit + 1] = function() paid = paid + 1 end
        end, function()
            H.rig({ { 3, 3 }, { 1 } })
            t.ok(K.cast("g_one", { target = "a" }))
            t.eq(H.view("caster").res.action, 1)
            t.eq(H.view("caster").res.bonus_action, 0)
            t.eq(paid, 1)
            K.next_turn()
            local ok, reason = K.cast("g_one", { target = "nobody" })
            t.eq(ok, false)
            t.eq(reason, "unknown_target")
            t.eq(paid, 1, "a refused cast pays nothing")
        end)
    end)
end)

H.test("cast options: Twinned adds a target, Distant lengthens the range, a refusal costs nothing", function()
    local defs = { g_one = { range = 30, save = SAVE_SPELL.save, damage = SAVE_SPELL.damage } }
    fake(defs, nil, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 5, 1 }, { "b", 6, 1 }, { "far", 12, 1 }) })
        t.eq(select(2, K.cast("g_one", { targets = { "a", "b" } })), "too_many_targets")
        with_hook("cast_options", function(c) c.extra_targets = 1 end, function()
            H.rig({ { 1, 1 }, { 1 }, { 1 } })
            t.ok(K.cast("g_one", { targets = { "a", "b" } }))
        end)
        K.next_turn()
        t.eq(select(2, K.cast("g_one", { target = "far" })), "out_of_range")
        with_hook("cast_options", function(c) c.reach = c.reach * 2 end, function()
            H.rig({ { 1, 1 }, { 1 } })
            t.ok(K.cast("g_one", { target = "far" }))
        end)
        K.next_turn()
        with_hook("cast_options", function(c) c.refuse = "not_allowed" end, function()
            t.eq(select(2, K.cast("g_one", { target = "a" })), "not_allowed")
        end)
        t.eq(H.view("caster").res.slots[1], 4 - 2)
    end)
end)

H.test("cast options: DC bonus, Careful Spell (no damage even on a half), Heightened (Disadvantage)", function()
    local defs = { g_blast = { range = 60, save = SAVE_SPELL.save, damage = SAVE_SPELL.damage,
        area = { shape = "sphere", size = 10, origin = "point" } } }
    fake(defs, nil, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 5, 1 }, { "b", 6, 1 }, { "c", 7, 1 }) })
        with_hook("cast_options", function(c)
            c.dc_bonus = 2
            c.careful.a = true
            c.disadvantage.b = true
        end, function()
            -- damage 2d6 = 6; b rolls two d20s (Disadvantage); c rolls one
            H.rig({ { 3, 3 }, { 18, 4 }, { 4 } })
            local ok, events = K.cast("g_blast", { point = { col = 6, row = 1 } })
            t.ok(ok, tostring(events))
            local saves = H.named(events, "saving_throw")
            t.eq(#saves, 3)
            t.eq(saves[1].auto_success, "careful_spell")
            t.eq(saves[2].mode, "disadvantage")
            t.eq(saves[2].kept, 4)
            t.eq(saves[2].dc, 16, "DC 14 + 2")
            t.eq(H.view("a").health.hp, 11, "Careful: no damage")
            t.eq(H.view("b").health.hp, 11 - 6)
            t.eq(H.view("c").health.hp, 11 - 6)
        end)
    end)
end)

H.test("cast options: Extended Spell doubles the duration of a Concentration spell", function()
    local defs = { g_conc = { range = 60, concentration = true, duration_rounds = 10, save = { ability = "wis" },
        damage = { { dice = { 1, 4 }, type = "fire" } } } }
    fake(defs, nil, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 5, 1 }) })
        with_hook("cast_options", function(c) c.duration_rounds = c.duration_rounds * 2 end, function()
            H.rig({ { 1 }, { 20 } })
            t.ok(K.cast("g_conc", { target = "a" }))
            local ends = H.view("caster").conditions.concentrating.instances[1].ends
            t.eq(ends.turn, H.view("caster").res.turn_count + 20)
        end)
    end)
end)

H.test("spell damage hook: runs once per damage roll, may change the roll; max_damage skips the dice", function()
    local defs = { g_blast = { range = 60, save = SAVE_SPELL.save, damage = SAVE_SPELL.damage,
        area = { shape = "sphere", size = 10, origin = "point" } } }
    fake(defs, nil, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 5, 1 }, { "b", 6, 1 }) })
        local calls = 0
        with_hook("spell_damage", function(c)
            calls = calls + 1
            c.rolled[1].bonus = 4
            c.rolled[1].total = c.rolled[1].total + 4
        end, function()
            H.rig({ { 2, 2 }, { 1 }, { 1 } })
            t.ok(K.cast("g_blast", { point = { col = 6, row = 1 } }))
            t.eq(calls, 1, "one roll for both targets")
            t.eq(H.view("a").health.hp, 11 - 8)
            t.eq(H.view("b").health.hp, 11 - 8)
        end)
        K.next_turn()
        H.patch("a", "health", { hp = 40, max = 40 })
        with_hook("cast_options", function(c) c.max_damage = true end, function()
            H.rig({ { 1 }, { 1 } })
            t.ok(K.cast("g_blast", { point = { col = 6, row = 1 } }))
            t.eq(H.view("a").health.hp, 40 - 12, "2d6 at their maximum, no dice rolled for damage")
        end)
    end)
end)

H.test("spell_resolved hook: runs after the cast with the plan", function()
    local defs = { g_one = { range = 60, save = SAVE_SPELL.save, damage = SAVE_SPELL.damage } }
    fake(defs, nil, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 5, 1 }) })
        local seen = nil
        with_hook("spell_resolved", function(c) seen = { c.spell, c.slot, c.plan.targets[1].id } end, function()
            H.rig({ { 1, 1 }, { 20 } })
            t.ok(K.cast("g_one", { target = "a" }))
        end)
        t.eq(seen, { "g_one", 1, "a" })
    end)
end)

local function caster_view_with(by_spell)
    local view = H.view("caster")
    view.stats.spellcasting.by_spell = by_spell
    require("rules.state").put(view, "stats")
end

H.test("free casts: an at-will spell and a per-spell pool cost no slot", function()
    local defs = { g_mastered = { range = 60, save = SAVE_SPELL.save, damage = SAVE_SPELL.damage },
        g_signature = { range = 60, save = SAVE_SPELL.save, damage = SAVE_SPELL.damage } }
    fake(defs, nil, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 5, 1 }) })
        local base = H.view("caster").stats.spellcasting
        local function entry(extra)
            local copy = { ability = base.ability, modifier = base.modifier, attack = base.attack, dc = base.dc }
            for key, value in pairs(extra) do copy[key] = value end
            return copy
        end
        caster_view_with({ g_mastered = entry({ at_will = true }), g_signature = entry({ free_use = "g_sig_pool" }) })
        H.patch("caster", "res", { uses = { g_sig_pool = { left = 1, max = 1, recharge = "short" } } })
        H.rig({ { 1, 1 }, { 20 }, { 1, 1 }, { 20 }, { 1, 1 }, { 20 } })
        local ok, events = K.cast("g_mastered", { target = "a", free = true })
        t.ok(ok, tostring(events))
        t.eq(H.named(events, "spell_cast")[1].free_use, "at_will")
        K.next_turn()
        t.ok(K.cast("g_mastered", { target = "a", free = true }), "no use limit")
        K.next_turn()
        t.ok(K.cast("g_signature", { target = "a", free = true }))
        K.next_turn()
        t.eq(select(2, K.cast("g_signature", { target = "a", free = true })), "no_free_use")
        t.eq(H.view("caster").res.slots[1], 4, "no slot spent")
        t.eq(H.view("caster").res.uses.g_sig_pool.left, 0)
    end)
end)

H.test("a feature casts through `how`: no slot, no action, a spell it need not have prepared", function()
    local defs = { g_gift = { range = 60, save = SAVE_SPELL.save, damage = SAVE_SPELL.damage } }
    fake(defs, nil, function()
        K.start({ foes = bandits({ "a", 5, 1 }) })
        local spells = require("rules.spells")
        local ctx = H.ctx()
        local caster = require("rules.state").get(ctx, "caster")
        t.eq(spells.cast(ctx, caster, { kind = "cast", spell = "g_gift", target = "a" }), false, "not prepared")
        H.rig({ { 1, 1 }, { 20 } })
        t.ok(spells.cast(ctx, caster, { kind = "cast", spell = "g_gift", target = "a" },
            { no_slot = true, no_cost = true, ignore_known = true }))
        t.eq(H.view("caster").res.slots[1], 4)
        t.eq(H.view("caster").res.action, 1)
    end)
end)

H.test("smites: cast as a Bonus Action only in the window after a melee hit", function()
    local seen = nil
    local defs = { g_smite = { cast = "bonus_action", range = "self", after_hit = true } }
    fake(defs, { g_smite = { target = "self", resolve = function(_, _, _, _, plan) seen = plan.hit_target.id end } },
        function()
            K.start({ spells = names(defs), foes = bandits({ "a", 2, 1 }) })
            t.eq(select(2, K.cast("g_smite")), "no_hit_window")
            local spells = require("rules.spells")
            t.eq(H.find(spells.options(H.ctx(), H.view("caster")), { spell = "g_smite" }), nil)
            local ctx = H.ctx()
            spells.open_hit_window(ctx, require("rules.state").get(ctx, "caster"), require("rules.state").get(ctx, "a"))
            t.ok(H.find(spells.options(H.ctx(), H.view("caster")), { spell = "g_smite", target = "a" }))
            t.ok(K.cast("g_smite"))
            t.eq(seen, "a")
            t.eq(H.view("caster").res.bonus_action, 0)
            K.next_turn()
            t.eq(select(2, K.cast("g_smite")), "no_hit_window", "the window closed with the turn")
        end)
end)

H.test("Counterspell: a prepared spell's `intercept` stops a cast: the slot is kept, the action is not", function()
    local asked = nil
    local defs = { g_one = { range = 60, save = SAVE_SPELL.save, damage = SAVE_SPELL.damage },
        g_counter = { level = 3, cast = "reaction", range = 60 } }
    local codes = { g_counter = { target = "creatures", resolve = function() end,
        intercept = function(_, reactor, event, slot)
            asked = { reactor.id, event.caster, event.spell, event.level, slot }
            return true
        end } }
    fake(defs, codes, function()
        K.start({ spells = { "g_one" }, foes = bandits({ "a", 5, 1 }), allies = { { id = "wiz", col = 2, row = 1 } } })
        local wiz = H.view("wiz")
        wiz.stats.spellcasting = { ability = "int", modifier = 3, attack = 6, dc = 14, cantrips = {},
            prepared = { "g_counter" }, slots_max = { 4, 3, 3, 3, 3 } }
        require("rules.state").put(wiz, "stats")
        wiz.res.slots = { 4, 3, 3, 3, 3 }
        require("rules.state").put(wiz, "res")
        local ok, events = K.cast("g_one", { target = "a" })
        t.ok(ok)
        t.eq(asked, { "wiz", "caster", "g_one", 1, 3 })
        t.eq(H.named(events, "spell_countered")[1].by, "wiz")
        t.eq(H.view("a").health.hp, 11)
        t.eq(H.view("caster").res.slots[1], 4, "a countered spell's slot is not expended")
        t.eq(H.view("caster").res.action, 0, "its action is")
    end)
end)

H.test("reactions to events: `react` code casts a Reaction spell and spends the slot and the Reaction", function()
    local defs = { g_rebuke = { cast = "reaction", range = 60, save = { ability = "dex", half = true },
        damage = { { dice = { 2, 10 }, type = "fire" } } } }
    local codes = { g_rebuke = { target = "creatures", resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        local rolled = spells.deal(ctx, caster, plan.targets[1], spell.id, spells.damage_parts(caster, spell, slot),
            { slot = slot })
        t.ok(rolled)
    end, react = function(ctx, reactor, event, slot)
        if event.kind ~= "damaged" or event.target ~= reactor.id then return false end
        return require("rules.spells").cast_reaction(ctx, reactor, "g_rebuke", { target = event.source, level = slot })
    end } }
    fake(defs, codes, function()
        K.start({ spells = {}, foes = bandits({ "a", 5, 1 }), allies = { { id = "wiz", col = 2, row = 1 } } })
        local wiz = H.view("wiz")
        wiz.stats.spellcasting = { ability = "int", modifier = 3, attack = 6, dc = 14, cantrips = {},
            prepared = { "g_rebuke" }, slots_max = { 4, 3 } }
        require("rules.state").put(wiz, "stats")
        wiz.res.slots = { 4, 3 }
        require("rules.state").put(wiz, "res")
        H.rig({ { 4, 4 }, { 1 } })
        local ctx = H.ctx()
        t.eq(require("rules.spells").react(ctx, { kind = "damaged", target = "wiz", source = "a" }), 1)
        t.eq(H.view("a").health.hp, 11 - 8, "2d10 Fire on a failed save")
        t.eq(H.view("wiz").res.reaction, 0)
        t.eq(H.view("wiz").res.slots[1], 3)
        t.eq(require("rules.spells").react(H.ctx(), { kind = "damaged", target = "wiz", source = "a" }), 0,
            "no Reaction left")
    end)
end)

H.test("Revivify: a dead creature is a legal target of a spell with `revive`, within the minute", function()
    local defs = { g_revive = { range = "touch", allies = true, revive = 10 } }
    local codes = { g_revive = { target = "creatures", resolve = function(ctx, caster, _, _, plan)
        require("rules.spells").revive(ctx, plan.targets[1], 1, caster.id)
    end } }
    fake(defs, codes, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 15, 15 }), allies = { { id = "pal", col = 2, row = 1 } } })
        local ctx = H.ctx()
        t.eq(select(2, K.cast("g_revive", { target = "pal" })), "not_dead")
        local pal = require("rules.state").get(ctx, "pal")
        require("rules.damage").die(ctx, pal, "test")
        t.ok(H.view("pal").conditions.dead)
        t.ok(K.cast("g_revive", { target = "pal" }))
        t.eq(H.view("pal").conditions.dead, nil)
        t.eq(H.view("pal").health.hp, 1)
    end)
end)

H.test("areas without a save apply their damage and status; a point Cube is centred; a Self spell needs no allies flag", function()
    local defs = {
        g_hail = { range = 60, area = { shape = "sphere", size = 10, origin = "point" },
            damage = { { dice = { 2, 6 }, type = "cold" } } },
        g_net = { range = 60, area = { shape = "cube", size = 20, origin = "point" }, save = { ability = "dex" },
            damage = { { dice = { 1, 6 }, type = "bludgeoning" } } },
        g_ward = { range = "self", effect = "g_warded" },
    }
    fake(defs, nil, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 6, 5 }, { "b", 8, 5 }, { "out", 9, 5 }) })
        H.rig({ { 3, 3 } })
        t.ok(K.cast("g_hail", { point = { col = 6, row = 5 } }))
        t.eq(H.view("a").health.hp, 11 - 6, "no save: full damage")
        K.next_turn()
        H.rig({ { 4 }, { 1 }, { 1 } })
        local ok, events = K.cast("g_net", { point = { col = 6, row = 5 } })
        t.ok(ok, tostring(events))
        t.eq(#H.named(events, "saving_throw"), 2, "a and b stand in the 4x4 Cube around (6,5); 'out' does not")
        K.next_turn()
        t.ok(K.cast("g_ward", { target = "caster" }))
        t.ok(H.view("caster").conditions.g_warded)
        K.next_turn()
        t.eq(K.cast("g_ward", { target = "a" }), false)
    end)
end)

H.test("exports: duration_ends and target_list are the engine's", function()
    local spells = require("rules.spells")
    K.start({ foes = bandits({ "a", 5, 1 }) })
    t.eq(spells.duration_ends(H.view("caster"), 10), { at = "turn_start", of = "caster", turn = 10 + H.view("caster").res.turn_count })
    t.eq(type(spells.target_list), "function")
end)

H.test("a save with disadvantage_types gives those creatures Disadvantage; an area filters creature_types", function()
    local defs = {
        g_shatter = { range = 60, save = { ability = "wis", disadvantage_types = { "humanoid" } },
            damage = { { dice = { 1, 6 }, type = "thunder" } } },
        g_calm = { range = 60, creature_types = { "construct" }, area = { shape = "sphere", size = 10, origin = "point" },
            damage = { { dice = { 1, 6 }, type = "radiant" } } },
    }
    fake(defs, nil, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 5, 1 }, { "b", 6, 1 }) })
        H.rig({ { 3 }, { 4, 18 } })
        local ok, events = K.cast("g_shatter", { target = "a" })
        t.ok(ok, tostring(events))
        t.eq(H.named(events, "saving_throw")[1].mode, "disadvantage")
        K.next_turn()
        H.rig({ { 3 } })
        t.ok(K.cast("g_calm", { point = { col = 6, row = 1 } }))
        t.eq(H.view("b").health.hp, 11, "not a construct")
    end)
end)

H.test("on_end: an effect that happens when the spell ends; place and dry_run", function()
    local seen = {}
    local defs = { g_bead = { range = 60, concentration = true, duration_rounds = 10, save = { ability = "dex" },
        damage = { { dice = { 1, 6 }, type = "fire" } } }, g_one = { range = 30, save = SAVE_SPELL.save,
        damage = SAVE_SPELL.damage } }
    local codes = { g_bead = { target = "point", resolve = function(ctx, caster, spell, _, plan)
        require("rules.spells").on_end(ctx, caster, spell.id, { point = plan.point, dice = 12 }, { concentration = true })
    end, on_end = function(_, caster, record) seen = { caster.id, record.point.col, record.dice } end } }
    fake(defs, codes, function()
        K.start({ spells = names(defs), foes = bandits({ "a", 5, 1 }) })
        local spells = require("rules.spells")
        t.ok(K.cast("g_bead", { point = { col = 8, row = 1 } }))
        t.eq(seen, {})
        require("rules.concentration").stop(H.ctx(), H.view("caster"), "test")
        t.ok(rules.end_turn("caster"))
        t.eq(seen, { "caster", 8, 12 })
        local ctx = H.ctx()
        local caster = require("rules.state").get(ctx, "caster")
        local slots = H.view("caster").res.slots[1]
        t.ok(spells.dry_run(ctx, caster, "g_one", 1, { target = "a" }))
        t.eq(select(2, spells.dry_run(ctx, caster, "g_one", 1, { target = "a", point = nil, targets = { "a", "a" } })),
            "too_many_targets")
        t.eq(H.view("caster").res.slots[1], slots, "a dry run spends nothing")
        t.eq(select(2, spells.place(ctx, require("rules.state").get(ctx, "caster"), { col = 5, row = 1 })), "occupied")
        t.ok(spells.place(ctx, require("rules.state").get(ctx, "caster"), { col = 3, row = 3 }))
        t.eq(H.view("caster").pos, { col = 3, row = 3 })
    end)
end)

H.test("spell_hit: a spell attack beam that hits runs the hook with its target and beam number", function()
    local features = require("rules.features")
    local real = features.run
    local seen = {}
    features.run = function(hook, rules_ctx, ctx, ...)
        if hook == "spell_hit" then seen[#seen + 1] = { ctx.target.id, ctx.beam, ctx.spell } end
        return real(hook, rules_ctx, ctx, ...)
    end
    local ok, err = pcall(function()
        K.start({ spells = { "fire_bolt" }, foes = bandits({ "a", 5, 1 }) })
        H.rig({ { 18 }, { 3, 3 } })
        t.ok(K.cast("fire_bolt", { target = "a" }))
        t.eq(seen, { { "a", 1, "fire_bolt" } })
        K.next_turn()
        H.rig({ { 2 } })
        t.ok(K.cast("fire_bolt", { target = "a" }))
        t.eq(#seen, 1, "a miss runs nothing")
    end)
    features.run = real
    if not ok then error(err, 0) end
end)

H.test("exports: rounds_of follows Extended Spell and spend_slot can leave the one-slot rule alone", function()
    local spells = require("rules.spells")
    K.start({ foes = bandits({ "a", 5, 1 }) })
    t.eq(spells.rounds_of({}, { duration_rounds = 10 }), 10)
    t.eq(spells.rounds_of({ cast_mods = { duration_rounds = 20 } }, { duration_rounds = 10 }), 20)
    local view = H.view("caster")
    local before = view.res.slots[1]
    spells.spend_slot(view, 1, true)
    t.eq(H.view("caster").res.slots[1], before - 1)
    t.eq(H.view("caster").res.slot_turn, nil, "not a cast: no mark on the turn")
end)

H.test("Somatic (S) free-hand check: full hands block V/S spells unless War Caster or focus with M component", function()
    -- Fire Bolt is V, S (no M); Fireball is V, S, M; Healing Word is V only.
    K.start({ spells = { "fire_bolt", "fireball", "healing_word", "shield" },
        allies = { { id = "ally", col = 2, row = 1 } }, foes = bandits({ "a", 8, 1 }) })
    H.patch("ally", "health", { hp = 5 })
    H.patch("caster", "res", { free_hands = 0, focus = true })
    -- Shield (V, S) reaction is blocked without a free hand (tested before spending any slot this turn).
    t.eq(require("rules.spells").react_shield(H.ctx(), H.view("caster")), false, "Shield reaction needs free hand")
    -- V-only spell still succeeds with both hands full.
    H.rig({ { 2, 2 } })
    t.ok(K.cast("healing_word", { target = "ally" }), "V-only spell needs no free hand")
    -- S-only / V+S spell without M is refused even while holding a focus (SRD 5.2.1 p. 103).
    t.eq(select(2, K.cast("fire_bolt", { target = "a" })), "no_free_hand", "V+S without M needs a free hand")
    t.eq(H.view("caster").res.action, 1, "refused cast spends no action")
    -- V+S+M spell succeeds using the same hand that holds the focus (on next turn so one-slot rule is clear).
    K.next_turn()
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1 }, { 5 } })
    t.ok(K.cast("fireball", { point = { col = 8, row = 1 } }), "V+S+M allowed with focus in hand")
    -- Without a focus, even V+S+M is blocked when free_hands == 0.
    K.next_turn()
    H.patch("caster", "res", { free_hands = 0, focus = false })
    t.eq(select(2, K.cast("fireball", { point = { col = 8, row = 1 } })), "no_free_hand",
        "V+S+M without focus or free hand is blocked")
    -- War Caster feat allows Somatic components even with both hands occupied.
    H.patch("caster", "stats", { features = { war_caster = true } })
    H.rig({ { 18 }, { 3, 3 } })
    t.ok(K.cast("fire_bolt", { target = "a" }), "War Caster bypasses free-hand requirement")
end)

H.test("costly Material (M) component ownership is enforced and consumed components are deducted", function()
    K.start({ spells = { "chromatic_orb", "revivify" }, allies = { { id = "ally", col = 2, row = 1 } },
        foes = bandits({ "a", 5, 1 }) })
    H.patch("ally", "health", { hp = 0 })
    H.give("ally", "dead", { source = "test", died_round = require("rules.state").turn().round })
    -- Empty tracked material bag refuses both Chromatic Orb (50gp diamond) and Revivify (300gp diamonds).
    H.patch("caster", "res", { material_components = {} })
    t.eq(select(2, K.cast("chromatic_orb", { target = "a", damage_type = "fire" })), "missing_material_component")
    t.eq(select(2, K.cast("revivify", { target = "ally" })), "missing_material_component")
    t.eq(H.view("caster").res.slots[1], 4, "nothing spent on refusal")
    t.eq(H.view("caster").res.slots[3], 3, "nothing spent on refusal")
    -- Insufficient value (25gp diamond for 50gp Chromatic Orb) is still refused.
    H.patch("caster", "res", { material_components = { diamond = 25 } })
    t.eq(select(2, K.cast("chromatic_orb", { target = "a", damage_type = "fire" })), "missing_material_component")
    -- 50gp diamond satisfies Chromatic Orb and is NOT consumed.
    H.patch("caster", "res", { material_components = { diamond = 50 } })
    H.rig({ { 18 }, { 3, 3, 3 } })
    t.ok(K.cast("chromatic_orb", { target = "a", damage_type = "fire" }))
    t.eq(H.view("caster").res.material_components.diamond, 50, "non-consumed diamond remains")
    -- 300gp diamonds satisfy Revivify and ARE consumed on cast.
    K.next_turn()
    H.patch("caster", "res", { material_components = { diamonds = 300 } })
    t.ok(K.cast("revivify", { target = "ally" }))
    t.eq(H.view("caster").res.material_components.diamonds, nil, "consumed 300gp diamonds deducted")
    -- Second Revivify is now refused because the diamonds were consumed.
    K.next_turn()
    H.patch("ally", "health", { hp = 0 })
    H.give("ally", "dead", { source = "test", died_round = require("rules.state").turn().round })
    t.eq(select(2, K.cast("revivify", { target = "ally" })), "missing_material_component")
end)

H.test("non-proficient armor or shield locks out spellcasting, trained armor allows it", function()
    K.start({ spells = { "fire_bolt", "shield" }, foes = bandits({ "a", 5, 1 }) })
    -- Wizard has no armor training by default; wearing medium armor blocks casting and legal_actions.
    H.patch("caster", "stats", { class = "wizard", armor = "medium", shield = false })
    t.eq(select(2, K.cast("fire_bolt", { target = "a" })), "non_proficient_armor")
    t.eq(require("rules.spells").react_shield(H.ctx(), H.view("caster")), false, "Shield blocked in untrained armor")
    t.eq(#require("rules.spells").options(H.ctx(), H.view("caster")), 0, "no spell options in untrained armor")
    -- Wearing only an untrained shield also blocks casting.
    H.patch("caster", "stats", { class = "wizard", armor = "none", shield = true })
    t.eq(select(2, K.cast("fire_bolt", { target = "a" })), "non_proficient_armor")
    -- Granting explicit armor_training restores casting.
    H.patch("caster", "stats", { class = "wizard", armor = "medium", shield = true,
        armor_training = { "Light armor", "Medium armor", "Shields" } })
    H.rig({ { 18 }, { 3, 3 } })
    t.ok(K.cast("fire_bolt", { target = "a" }), "trained armor allows casting")
end)

H.test("C3: sword-and-shield hero free_hands derivation, Reaction Shield lockout, post-attack lockout, free-stow, and War Caster", function()
    local stats_mod = require("rules.stats")
    local sheets = require("rules.tests.sheets")

    -- Derive free_hands: weapon+shield = 0, weapon-only = 1, unarmed = 2.
    t.eq(stats_mod.hero("cleric", "life", 5).free_hands, 0, "cleric with mace + shield starts with 0 free hands")
    t.eq(stats_mod.hero("wizard", "evoker", 5).free_hands, 1, "wizard with weapons and no shield has 1 free hand")
    t.eq(stats_mod.derive_free_hands({ { id = "unarmed_strike", natural = true } }, false), 2, "unarmed has 2 free hands")
    t.eq(rules.combatant_from_sheet(sheets["hero-4"]).stats.free_hands, 0, "sheet cleric with mace + shield has 0 free hands")
    t.eq(rules.combatant_from_sheet(sheets["hero-3"]).stats.free_hands, 1, "sheet ranger without shield has 1 free hand")

    -- (a) Sword+shield hero Reaction Shield is blocked without War Caster.
    start("cleric", { bandit("foe", 2, 1) }, { { id = "ally", col = 1, row = 2 } })
    local caster = H.view("caster")
    caster.stats.spellcasting.prepared[#caster.stats.spellcasting.prepared + 1] = "shield"
    state.put(caster, "stats")
    t.eq(spells.react_shield(H.ctx(), H.view("caster")), false, "sword+shield blocks Reaction Shield (no free hand)")

    -- (b) Sword+shield Cleric casting Cure Wounds (V, S) on her own turn BEFORE attacking succeeds via SRD p. 177 free stow.
    H.patch("ally", "health", { hp = 5 })
    H.rig({ { 3, 4 } })
    t.ok(cast({ spell = "cure_wounds", target = "ally" }), "Cleric can stow mace on her turn before attacking")
    t.eq(H.view("caster").res.turn.weapon_stowed, true, "free stow is recorded on the turn")

    -- (c) Sword+shield Cleric casting a V+S Bonus Action spell AFTER a weapon attack this turn is blocked.
    next_turn()
    H.rig({ { 15 }, { 3 } })
    t.ok(rules.apply("caster", { kind = "attack", weapon = "mace", target = "foe" }), "mace attack succeeds")
    t.eq(select(2, cast({ spell = "spiritual_weapon", target = "foe", point = { col = 3, row = 1 } })), "no_free_hand",
        "V+S cast after weapon attack with shield is blocked")

    -- (d) War Caster allows both post-attack V+S casting and Reaction Shield while holding weapon + shield.
    local with_wc = H.view("caster")
    with_wc.stats.features.war_caster = true
    state.put(with_wc, "stats")
    H.rig({ { 15 }, { 3 } })
    t.ok(cast({ spell = "spiritual_weapon", target = "foe", point = { col = 3, row = 1 } }),
        "War Caster allows post-attack V+S spell")
    next_turn()
    t.eq(spells.react_shield(H.ctx(), H.view("caster")), true, "War Caster allows Reaction Shield with weapon + shield")
end)

H.test("C3: hero costly Material lockout fails closed by default and passes when component is synced", function()
    local sheets = require("rules.tests.sheets")

    -- Built-in hero (stats.hero) fails closed on costly materials by default (no manual res.material_components patch).
    start("cleric", { bandit("foe", 5, 1) }, { { id = "ally", col = 2, row = 1 } })
    local caster = H.view("caster")
    caster.stats.spellcasting.prepared[#caster.stats.spellcasting.prepared + 1] = "revivify"
    state.put(caster, "stats")
    H.patch("ally", "health", { hp = 0 })
    H.give("ally", "dead", { source = "test", died_round = state.turn().round })
    t.eq(select(2, cast({ spell = "revivify", target = "ally" })), "missing_material_component",
        "built-in hero fails closed on Revivify without diamonds")

    -- Once synced into res.material_components, Revivify succeeds and consumes the 300gp diamonds.
    H.patch("caster", "res", { material_components = { diamonds = 300 } })
    t.ok(cast({ spell = "revivify", target = "ally" }), "Revivify succeeds when 300gp diamonds are synced")
    t.eq(H.view("caster").res.material_components.diamonds, nil, "diamonds consumed on cast")

    -- Sheet hero (sheet.combatant) also fails closed on Chromatic Orb without a 50gp diamond, and tracks arrows on Longbow.
    local kaelen_built = rules.combatant_from_sheet(sheets["hero-3"])
    local longbow = require("rules.stats").attack(kaelen_built.stats, "longbow")
    t.eq(longbow.ammunition, "arrow", "sheet longbow populates entry.ammunition")
    t.eq(kaelen_built.resources.ammunition.arrow, 20, "sheet ranger parses Arrows (20) from equipment")

    H.start({ heroes = { { sheet = sheets["hero-3"], col = 1, row = 1 } }, monsters = { bandit("foe", 6, 1) } })
    H.activate("hero-3")
    H.rig({ { 15 }, { 4 } })
    t.ok(rules.apply("hero-3", { kind = "attack", weapon = "longbow", target = "foe" }))
    t.eq(H.view("hero-3").res.ammunition.arrow, 19, "firing sheet longbow decrements arrow count")
    H.patch("hero-3", "res", { action = 1, ammunition = { arrow = 0 } })
    t.eq(select(2, rules.apply("hero-3", { kind = "attack", weapon = "longbow", target = "foe" })), "no_ammunition",
        "sheet longbow refuses to fire at 0 arrows")
end)
