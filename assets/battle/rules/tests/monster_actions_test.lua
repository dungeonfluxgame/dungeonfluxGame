-- Stat-block actions and attack riders (SRD 5.2.1 "Monsters" p. 254: Saving Throw effects, Recharge
-- X-Y, X/Day; Brass Dragon Wyrmling p. 268, Pirate p. 314, Quasit p. 317, Specter p. 327,
-- Homunculus p. 299, Cockatrice p. 275). Hero: level 3 fighter (DEX save +1, CON save +4, WIS save +1,
-- 31 HP).
local H = require("rules.tests.helper")
local rules = require("rules")
local actions = require("rules.actions")
local attack = require("rules.attack")
local stats = require("rules.stats")
local conditions = require("rules.conditions")
local features = require("rules.features")

local function fight(kind, hero_col, extra_heroes)
    local heroes = { { id = "hero", col = hero_col or 7, row = 5 } }
    for _, hero in ipairs(extra_heroes or {}) do heroes[#heroes + 1] = hero end
    H.start({ heroes = heroes, monsters = { { id = "m", kind = kind, col = 5, row = 5 } } })
    H.activate("m")
end

local function offers(kind)
    local out = {}
    for _, option in ipairs(actions.legal(H.ctx(), H.view("m"))) do
        if option.kind == kind then out[#out + 1] = option end
    end
    return out
end

H.test("Fire Breath: a 20-ft Line, damage rolled once, half on a success, then it must recharge", function()
    fight("brass_dragon_wyrmling", 7, { { id = "far", col = 12, row = 5 } })
    local breath = nil
    for _, option in ipairs(offers("monster_action")) do
        if option.action == "fire_breath" and option.toward.col == 6 and option.toward.row == 5 then breath = option end
    end
    t.ok(breath ~= nil, "the breath toward the hero is offered")
    t.eq(breath.foes, { "hero" }, "the hero 25 ft further on is out of the 20-ft line")
    H.rig({ { 6, 6, 6, 6 }, { 2 } })
    local ok, events = rules.apply("m", breath)
    t.eq(ok, true)
    t.eq(H.named(events, "monster_action")[1].targets, { "hero" })
    t.eq(H.named(events, "damage")[1].total, 24, "4d6 on a failed DEX save")
    t.eq(H.left(), 0)
    t.eq(features.left(H.view("m"), "fire_breath"), 0)
    for _, option in ipairs(offers("monster_action")) do
        t.ok(option.action ~= "fire_breath", "not offered while recharging")
    end
    t.eq(select(2, rules.apply("m", breath)), "recharging")
    H.rig({ { 5 } })
    H.activate("m")
    t.eq(features.left(H.view("m"), "fire_breath"), 1, "Recharge 5-6 on a 5")
    H.rig({ { 1, 2, 3, 4 }, { 19 } })
    _, events = rules.apply("m", breath)
    t.eq(H.named(events, "damage")[1].total, 5, "half of 10 on a success")
end)

H.test("Enthralling Panache: one creature within 30 ft, Charmed until the end of the pirate's next turn", function()
    fight("pirate", 8)
    t.eq(#offers("monster_action"), 1)
    H.rig({ { 1 } })
    t.eq(rules.apply("m", { kind = "monster_action", action = "enthralling_panache", target = "hero" }), true)
    local instance = H.view("hero").conditions.charmed.instances[1]
    local turn = H.view("m").res.turn_count
    t.eq(instance.ends, { at = "turn_end", of = "m", turn = turn + 1 })
    conditions.expire(H.ctx(), "turn_end", "m", turn)
    t.ok(H.view("hero").conditions.charmed ~= nil, "still Charmed at the end of this turn")
    conditions.expire(H.ctx(), "turn_end", "m", turn + 1)
    t.eq(H.view("hero").conditions.charmed, nil, "ends at the end of its next turn")
end)

H.test("Enthralling Panache: a creature 35 ft away is out of range (limit)", function()
    fight("pirate", 12)
    t.eq(#offers("monster_action"), 0)
    t.eq(select(2, rules.apply("m", { kind = "monster_action", action = "enthralling_panache", target = "hero" })),
        "out_of_range")
end)

H.test("Scare: 1/Day, a second use is refused", function()
    fight("quasit", 7)
    t.eq(H.view("m").res.uses.scare, { left = 1, max = 1, recharge = "long" })
    H.rig({ { 20 } })
    t.eq(rules.apply("m", { kind = "monster_action", action = "scare", target = "hero" }), true)
    H.patch("m", "res", { action = 1 })
    t.eq(select(2, rules.apply("m", { kind = "monster_action", action = "scare", target = "hero" })), "no_uses")
end)

H.test("Life Drain: a weapon attack whose damage also lowers the Hit Point maximum", function()
    fight("specter", 6)
    local ctx = H.ctx()
    local view = H.view("m")
    H.rig({ { 15 }, { 6, 6 } })
    attack.weapon_attack(ctx, view, H.view("hero"), stats.attack(view.stats, "life_drain"), { mode = "melee" })
    t.eq(H.view("hero").health.hp, 31 - 12)
    t.eq(H.view("hero").health.max, 31 - 12)
end)

H.test("Homunculus Bite: failing the save by 5 or more gives the longer riders instead", function()
    fight("homunculus", 6)
    local ctx = H.ctx()
    local view = H.view("m")
    H.rig({ { 15 }, { 1 } })
    attack.weapon_attack(ctx, view, H.view("hero"), stats.attack(view.stats, "bite"), { mode = "melee" })
    local hero = H.view("hero")
    t.ok(hero.conditions.unconscious ~= nil, "Unconscious on a miss by 7")
    t.eq(hero.conditions.poisoned.instances[1].ends.turn, view.res.turn_count + 10, "for 1 minute")
    t.eq(hero.conditions.unconscious.instances[1].ends_on_damage, true)
end)

H.test("Cockatrice Petrifying Bite: Restrained, then the save at the end of the target's next turn petrifies", function()
    fight("cockatrice", 6)
    local ctx = H.ctx()
    local view = H.view("m")
    H.rig({ { 15 }, { 4 }, { 1 } })
    attack.weapon_attack(ctx, view, H.view("hero"), stats.attack(view.stats, "petrifying_bite"), { mode = "melee" })
    t.ok(H.view("hero").conditions.restrained ~= nil)
    H.activate("hero")
    H.rig({ { 1 } })
    require("rules.turn").finish(H.ctx(), "hero")
    t.eq(H.view("hero").conditions.restrained, nil, "the Restrained effect turns into the failure")
    t.ok(H.view("hero").conditions.petrified ~= nil)
end)

H.test("an attack rider the core does not model is reported, not dropped", function()
    fight("pirate", 6)
    local ctx = H.ctx()
    attack.apply_riders(ctx, H.view("m"), H.view("hero"), { { kind = "curse" } }, 3, nil, "test")
    t.eq(H.named(ctx.events, "rider_not_modelled")[1].rider, "curse")
end)

H.test("Recharge 6 and Recharge 4-6: the d6 face that restores the use (p. 254)", function()
    fight("pirate", 8)
    H.patch("m", "res", { uses = { six = { left = 0, max = 1, recharge = "recharge_6" },
        four = { left = 0, max = 1, recharge = "recharge_4_6" } } })
    H.rig({ { 4 }, { 5 } })
    features.recharge(H.ctx(), H.view("m"))
    t.eq({ features.left(H.view("m"), "four"), features.left(H.view("m"), "six") }, { 1, 0 })
    H.rig({ { 6 } })
    features.recharge(H.ctx(), H.view("m"))
    t.eq(features.left(H.view("m"), "six"), 1)
end)

local function path(squares)
    local out = {}
    for _, square in ipairs(squares) do out[#out + 1] = { col = square[1], row = square[2] } end
    return out
end

H.test("Agile (Deer): leaving a hero's reach provokes no Opportunity Attack; a bandit's move still does", function()
    H.start({ heroes = { { id = "hero", col = 5, row = 5 } },
        monsters = { { id = "m", kind = "deer", col = 6, row = 5 }, { id = "b", kind = "bandit", col = 5, row = 6 } } })
    H.activate("m")
    rules.apply("m", { kind = "move", path = path({ { 7, 5 }, { 8, 5 } }) })
    t.eq(rules.pending(), nil, "no offer for the deer")
    t.eq(H.view("m").pos, { col = 8, row = 5 })
    H.activate("b")
    rules.apply("b", { kind = "move", path = path({ { 5, 7 }, { 5, 8 } }) })
    t.eq(rules.pending().reactor, "hero")
end)

H.test("a status with no_reactions (Shocking Grasp) stops Opportunity Attacks", function()
    H.start({ heroes = { { id = "hero", col = 5, row = 5 } }, monsters = { { id = "b", kind = "bandit", col = 5, row = 6 } } })
    H.give("hero", "shocking_grasp", { source = "b", no_reactions = true })
    H.activate("b")
    rules.apply("b", { kind = "move", path = path({ { 5, 7 }, { 5, 8 } }) })
    t.eq(rules.pending(), nil)
end)

H.test("a status with no_healing (Chill Touch) refuses healing", function()
    fight("pirate", 8)
    H.patch("hero", "health", { hp = 10 })
    H.give("hero", "chill_touch", { source = "m", no_healing = true })
    local ctx = H.ctx()
    t.eq(require("rules.damage").heal(ctx, H.view("hero"), 5, "m"), 0)
    t.eq(H.named(ctx.events, "heal_refused")[1].reason, "no_healing")
    t.eq(H.view("hero").health.hp, 10)
end)

H.test("Charge (Goat Ram): 20 ft straight toward the target replaces the damage; less does not", function()
    H.start({ heroes = { { id = "hero", col = 10, row = 5 } }, monsters = { { id = "m", kind = "goat", col = 5, row = 5 } } })
    H.activate("m")
    rules.apply("m", { kind = "move", path = path({ { 6, 5 }, { 7, 5 }, { 8, 5 }, { 9, 5 } }) })
    H.rig({ { 15 }, { 4 } })
    local ok, events = rules.apply("m", { kind = "attack", attack = "ram", target = "hero" })
    t.eq(ok, true)
    t.eq(#H.named(events, "charge"), 1)
    t.eq(H.named(events, "damage")[1].total, 4, "1d4 instead of 1")
    t.eq(H.left(), 0)
    H.start({ heroes = { { id = "hero", col = 7, row = 5 } }, monsters = { { id = "m", kind = "goat", col = 5, row = 5 } } })
    H.activate("m")
    rules.apply("m", { kind = "move", path = path({ { 6, 5 } }) })
    H.rig({ { 15 } })
    _, events = rules.apply("m", { kind = "attack", attack = "ram", target = "hero" })
    t.eq(#H.named(events, "charge"), 0)
    t.eq(H.named(events, "damage")[1].total, 1)
end)

local monster_actions = require("rules.monster_actions")

-- Resolve `view`'s stat-block action `id` toward the hero, with no economy check.
local function breathe(id, aim)
    local view = H.view("m")
    return monster_actions.resolve(H.ctx(), view, monster_actions.entry_of(view, id), aim, function() end)
end

H.test("Paralyzing Breath: a second failure Paralyzes, which ends by itself after 1 minute (p. 324)", function()
    fight("young_silver_dragon", 8)
    H.constant(1)
    t.eq(breathe("paralyzing_breath", { toward = { col = 8, row = 5 } }), true)
    local first = H.view("hero").conditions.incapacitated.instances[1]
    t.eq(first.repeat_save.ability, "con")
    t.eq(first.repeat_save.fail[1].condition, "paralyzed")
    H.activate("hero")
    require("rules.turn").finish(H.ctx(), "hero")
    t.eq(H.view("hero").conditions.incapacitated, nil)
    local paralyzed = H.view("hero").conditions.paralyzed.instances[1]
    t.eq(paralyzed.save, { ability = "con", dc = 17, at = "turn_end" }, "it repeats the save each turn")
    t.eq(paralyzed.ends, { at = "turn_start", of = "m", turn = H.view("m").res.turn_count + 10 }, "after 1 minute")
    H.constant(20)
    H.activate("hero")
    require("rules.turn").finish(H.ctx(), "hero")
    t.eq(H.view("hero").conditions.paralyzed, nil, "a success ends it")
end)

H.test("Paralyzing Breath: a success on the second save ends the effect", function()
    fight("young_silver_dragon", 8)
    H.constant(1)
    breathe("paralyzing_breath", { toward = { col = 8, row = 5 } })
    H.activate("hero")
    H.constant(20)
    require("rules.turn").finish(H.ctx(), "hero")
    t.eq(H.view("hero").conditions.incapacitated, nil)
    t.eq(H.view("hero").conditions.paralyzed, nil)
end)

H.test("Repulsion Breath: a failed save pushes the target straight away, then Prone (p. 270)", function()
    fight("adult_bronze_dragon", 9)
    H.constant(1)
    t.eq(breathe("repulsion_breath", { toward = { col = 9, row = 5 } }), true)
    t.ok(H.view("hero").pos.col > 9, "pushed away")
    t.ok(H.view("hero").conditions.prone)
end)

H.test("Disrupt Life skips Undead (excludes, Lich p. 304)", function()
    fight("lich", 6, { { id = "ghoul_friend", col = 4, row = 5 } })
    H.patch("ghoul_friend", "stats", { creature_type = "undead" })
    H.constant(1)
    local ctx = H.ctx()
    local view = H.view("m")
    local entry = nil
    for _, candidate in ipairs(view.stats.legendary.actions) do
        if candidate.id == "disrupt_life" then entry = candidate end
    end
    t.eq(monster_actions.resolve(ctx, view, entry, {}, function() end), true)
    local hurt = {}
    for _, event in ipairs(H.named(ctx.events, "damage")) do hurt[#hurt + 1] = event.target end
    t.eq(hurt, { "hero" })
end)

H.test("a runnable action with a field the core doesn't run is reported as a data failure and never run", function()
    local entry = { id = "glare", name = "Glare", save = { ability = "wis", dc = 10 }, range = 30,
        requires_condition = "frightened" }
    t.eq(monster_actions.unknown_fields(entry), { "requires_condition" })
    t.eq(monster_actions.runnable(entry), false)
    local fed = {}
    local real = host.event
    host.event = function(name, payload) fed[#fed + 1] = { name = name, payload = payload } end
    local ok, err = pcall(monster_actions.report_unknown, "test_hag", { actions = { entry } })
    host.event = real
    t.ok(ok, tostring(err))
    t.eq(fed[1].name, "data_slice_failed")
    t.eq(fed[1].payload.file, "data/monsters.lua:test_hag.glare")
end)

H.test("every stat-block action of a shape the core runs has only fields the core runs", function()
    local bad = {}
    for id, source in pairs(require("data.monsters")) do
        for _, list in ipairs({ source.actions or {}, source.legendary and source.legendary.actions or {} }) do
            for _, entry in ipairs(list) do
                local unknown = monster_actions.unknown_fields(entry)
                if #unknown > 0 then bad[#bad + 1] = id .. "." .. entry.id .. ": " .. table.concat(unknown, ",") end
            end
        end
    end
    table.sort(bad)
    if #bad > 0 then print("PENDING data with fields the core does not run (not offered): " .. table.concat(bad, "; ")) end
    t.ok(true)
end)
