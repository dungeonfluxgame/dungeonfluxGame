-- Challenge Rating 1 stat blocks (data/monsters/cr_1.lua; trait code rules/features/monsters/cr_1.lua).
-- Traits are granted by hand (H.feature) until R1 reaches Stats.features; requests-cr_1.md lists the gaps.
local H = require("rules.tests.helper")
local MK = require("rules.tests.monsters.kit")
local rules = require("rules")
local conditions = require("rules.conditions")
local damage = require("rules.damage")
local features = require("rules.features")
local saves = require("rules.saves")

-- A test the core cannot run yet: it passes and says what is waiting (requests-cr_1.md).
local function pending(name, why)
    H.test(name .. " (PENDING)", function() print("PENDING " .. name .. ": " .. why) end)
end

-- id, AC, HP, Speed, Initiative, size, Passive Perception (the stat block's header and senses).
local STAT_ROWS = {
    { "animated_armor", 18, 33, 25, 2, "medium", 6 },
    { "brass_dragon_wyrmling", 15, 22, 30, 2, "medium", 14 },
    { "bugbear_warrior", 14, 33, 30, 2, "medium", 10 },
    { "copper_dragon_wyrmling", 16, 22, 30, 3, "medium", 14 },
    { "death_dog", 12, 39, 40, 2, "medium", 15 },
    { "dryad", 16, 22, 30, 1, "medium", 14 },
    { "ghoul", 12, 22, 30, 2, "medium", 10 },
    { "goblin_boss", 17, 21, 30, 2, "small", 9 },
    { "harpy", 11, 38, 20, 1, "medium", 10 },
    { "hippogriff", 11, 26, 40, 1, "large", 15 },
    { "imp", 13, 21, 20, 3, "tiny", 11 },
    { "pirate", 14, 33, 30, 5, "medium", 11 },
    { "quasit", 13, 25, 40, 3, "tiny", 10 },
    { "specter", 12, 22, 30, 2, "medium", 10 },
    { "sphinx_of_wonder", 13, 24, 20, 3, "tiny", 11 },
    { "spy", 12, 27, 30, 4, "medium", 16 },
    { "brown_bear", 11, 22, 40, 1, "large", 13 },
    { "dire_wolf", 14, 22, 50, 2, "large", 15 },
    { "giant_eagle", 13, 26, 10, 3, "large", 16 },
    { "giant_hyena", 12, 45, 50, 2, "large", 13 },
    { "giant_octopus", 11, 45, 10, 1, "large", 14 },
    { "giant_spider", 14, 26, 30, 3, "large", 14 },
    { "giant_toad", 11, 39, 30, 1, "large", 10 },
    { "giant_vulture", 10, 25, 10, 0, "large", 13 },
    { "lion", 12, 22, 50, 2, "large", 13 },
    { "swarm_of_piranhas", 13, 28, 5, 3, "medium", 8 },
    { "tiger", 13, 30, 40, 3, "large", 13 },
}

H.test("cr_1 data: every stat block is complete and consistent (hp = hit dice average, saves, PB)", function()
    t.eq(MK.check_band("cr_1"), {})
end)

H.test("cr_1: 27 stat blocks", function()
    local count = 0
    for _ in pairs(require("data.monsters.cr_1")) do count = count + 1 end
    t.eq(count, 27)
end)

for _, row in ipairs(STAT_ROWS) do
    H.test(row[1] .. ": stat block (AC, HP, Speed, Initiative, size, Passive Perception, CR 1, 200 XP)", function()
        local m = require("data.monsters.cr_1")[row[1]]
        t.eq({ m.ac, m.hp, m.speed, m.initiative, m.size, m.senses.passive_perception, m.cr, m.xp },
            { row[2], row[3], row[4], row[5], row[6], row[7], "1", 200 })
    end)
end

MK.attack_tests("cr_1")

---------------------------------------------------------------- Pack Tactics (core, traits.pack_tactics)

-- Dire Wolf, Giant Vulture and Lion: an ally (3, 6) beside the hero (4, 5) gives Advantage.
local function pack_tactics_tests(kind, name, attack, dice)
    H.test(name .. ": Pack Tactics gives Advantage with an ally beside the target", function()
        H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
            { id = "m", kind = kind, col = 5, row = 5 }, { id = "pal", kind = kind, col = 3, row = 6 } } })
        H.activate("m")
        H.rig({ { 3, 17 }, table.unpack(dice) })
        local _, events = rules.apply("m", { kind = "attack", attack = attack, target = "hero", mode = "melee" })
        local roll = H.named(events, "attack_roll")[1]
        t.eq(roll.roll_mode, "advantage")
        t.eq(roll.kept, 17)
    end)
    H.test(name .. ": no Pack Tactics when the ally is Incapacitated", function()
        H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
            { id = "m", kind = kind, col = 5, row = 5 }, { id = "pal", kind = kind, col = 3, row = 6 } } })
        H.give("pal", "incapacitated")
        H.activate("m")
        H.rig({ { 3 }, table.unpack(dice) })
        local _, events = rules.apply("m", { kind = "attack", attack = attack, target = "hero", mode = "melee" })
        t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
    end)
end

pack_tactics_tests("dire_wolf", "Dire Wolf", "bite", { { 1 } })
pack_tactics_tests("giant_vulture", "Giant Vulture", "gouge", { { 1, 1 } })
pack_tactics_tests("lion", "Lion", "rend", { { 1 } })

---------------------------------------------------------------- Magic Resistance (shared, rules/features/monsters.lua)

local function magic_resistance_tests(kind, name)
    H.test(name .. ": Magic Resistance gives Advantage on a save against a spell", function()
        MK.fight(kind)
        H.feature("m", "magic_resistance")
        H.rig({ { 3, 17 } })
        local result = saves.roll(H.ctx(), H.view("m"), "dex", 10, { reason = "sacred_flame" })
        t.eq(result.mode, "advantage")
    end)
    H.test(name .. ": no Advantage on a save that is not against a spell", function()
        MK.fight(kind)
        H.feature("m", "magic_resistance")
        H.rig({ { 5 } })
        local result = saves.roll(H.ctx(), H.view("m"), "dex", 10, { reason = "poison" })
        t.eq(result.mode, "normal")
    end)
end

magic_resistance_tests("dryad", "Dryad")
magic_resistance_tests("imp", "Imp")
magic_resistance_tests("quasit", "Quasit")
magic_resistance_tests("sphinx_of_wonder", "Sphinx of Wonder")

---------------------------------------------------------------- Animated Armor, Brass, Copper, Ghoul, Imp: immunities

H.test("Animated Armor: Immunity to Psychic damage", function()
    MK.fight("animated_armor")
    local event = damage.apply(H.ctx(), H.view("m"), { { type = "psychic", total = 9, faces = { 9 }, sides = 8 } }, {})
    t.eq(event.total, 0)
    t.eq(H.view("m").health.hp, 33)
end)

H.test("Animated Armor: Frightened is a Condition immunity", function()
    MK.fight("animated_armor")
    t.eq(conditions.add(H.ctx(), H.view("m"), "frightened", { source = "hero" }), false)
end)

H.test("Brass Dragon Wyrmling: Immunity to Fire damage", function()
    MK.fight("brass_dragon_wyrmling")
    local event = damage.apply(H.ctx(), H.view("m"), { { type = "fire", total = 9, faces = { 9 }, sides = 10 } }, {})
    t.eq(event.total, 0)
end)

H.test("Copper Dragon Wyrmling: Immunity to Acid damage", function()
    MK.fight("copper_dragon_wyrmling")
    local event = damage.apply(H.ctx(), H.view("m"), { { type = "acid", total = 9, faces = { 9 }, sides = 10 } }, {})
    t.eq(event.total, 0)
end)

pending("Brass Dragon Wyrmling: Fire Breath",
    "a line area action with Recharge 5-6 and a Dexterity save (no actions yet)")
pending("Brass Dragon Wyrmling: Sleep Breath", "a cone with a Constitution save, Incapacitated then repeat save")
pending("Copper Dragon Wyrmling: Acid Breath", "a line area action with Recharge 5-6 and a Dexterity save")
pending("Copper Dragon Wyrmling: Slowing Breath", "a cone with Reaction, Speed and action-economy effects")

H.test("Ghoul: Immunity to Poison damage", function()
    MK.fight("ghoul")
    local event = damage.apply(H.ctx(), H.view("m"), { { type = "poison", total = 4, faces = { 4 }, sides = 4 } }, {})
    t.eq(event.total, 0)
end)

H.test("Ghoul: no immunity to Necrotic damage (its Bite adds 1d6 Necrotic)", function()
    MK.fight("ghoul")
    local event = damage.apply(H.ctx(), H.view("m"), { { type = "necrotic", total = 6, faces = { 6 }, sides = 6 } }, {})
    t.eq(event.total, 6)
end)

H.test("Imp: Immunity to Fire, Resistance to Cold, Immunity to Poisoned", function()
    MK.fight("imp")
    t.eq(damage.apply(H.ctx(), H.view("m"), { { type = "fire", total = 9, faces = { 9 }, sides = 10 } }, {}).total, 0)
    t.eq(damage.apply(H.ctx(), H.view("m"), { { type = "cold", total = 8, faces = { 8 }, sides = 8 } }, {}).total, 4)
    t.eq(conditions.add(H.ctx(), H.view("m"), "poisoned", { source = "hero" }), false)
end)

H.test("Quasit: Resistance to Fire damage halves it", function()
    MK.fight("quasit")
    local event = damage.apply(H.ctx(), H.view("m"), { { type = "fire", total = 8, faces = { 8 }, sides = 8 } }, {})
    t.eq(event.total, 4)
end)

H.test("Quasit: Immunity to Poison damage", function()
    MK.fight("quasit")
    local event = damage.apply(H.ctx(), H.view("m"), { { type = "poison", total = 6, faces = { 6 }, sides = 6 } }, {})
    t.eq(event.total, 0)
end)

---------------------------------------------------------------- Bugbear Warrior: Grab and Light Hammer

H.test("Bugbear Warrior: a Grab hit grapples a Medium target", function()
    MK.fight("bugbear_warrior")
    H.rig({ { 19 }, { 1, 1 } })
    rules.apply("m", { kind = "attack", attack = "grab", target = "hero", mode = "melee" })
    t.ok(conditions.has(H.view("hero"), "grappled"))
end)

H.test("Bugbear Warrior: a Grab hit does not grapple a Large target", function()
    MK.fight("bugbear_warrior")
    H.patch("hero", "info", { size = "large" })
    H.rig({ { 19 }, { 1, 1 } })
    rules.apply("m", { kind = "attack", attack = "grab", target = "hero", mode = "melee" })
    t.eq(conditions.has(H.view("hero"), "grappled"), false)
end)

H.test("Bugbear Warrior: Light Hammer at 25 ft is beyond its 20 ft normal range: Disadvantage", function()
    MK.fight("bugbear_warrior", { hero_at = { 10, 5 } })
    H.rig({ { 19, 4 }, { 1, 1, 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "light_hammer", target = "hero", mode = "ranged" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "disadvantage")
end)

H.test("Bugbear Warrior: Light Hammer at 70 ft is beyond its 60 ft long range", function()
    MK.fight("bugbear_warrior", { hero_at = { 19, 5 } })
    local ok = rules.apply("m", { kind = "attack", attack = "light_hammer", target = "hero", mode = "ranged" })
    t.eq(ok, false)
end)

pending("Bugbear Warrior: Abduct", "free grappled-creature movement (no movement hook yet)")
pending("Bugbear Warrior: Light Hammer Advantage against a creature it Grapples", "no roll-mode condition field")

---------------------------------------------------------------- Death Dog, Ghoul, Pirate, Giant Hyena, others (pending)

pending("Death Dog: Bite poison save", "a Constitution save with a Poisoned condition and repeat saves (save rider)")
pending("Dryad: Spellcasting", "spells as actions with per-day uses (no spellcasting on monsters yet)")
pending("Dryad: Tree Stride", "a teleport between Large trees as a Bonus Action")
pending("Goblin Boss: Redirect Attack",
    "a Reaction that swaps the target with an ally (reactions cannot pause an attack)")
pending("Harpy: Luring Song", "an emanation save with Charmed and forced movement (no actions yet)")
pending("Hippogriff: Flyby", "no Opportunity Attack when leaving reach while flying (no hook)")
pending("Imp: Invisibility", "a self-cast spell as an action")
pending("Imp: Shape-Shift", "changing form and Speed")
pending("Pirate: Enthralling Panache", "a Wisdom save with Charmed until the start of the pirate's next turn")
pending("Quasit: Rend Poisoned rider", "Poisoned until the start of the quasit's next turn (end_of_source_next_turn)")
pending("Quasit: Invisibility", "a self-cast spell as an action")
pending("Quasit: Scare", "a Wisdom save, 1/Day, Frightened with repeat saves")
pending("Quasit: Shape-Shift", "changing form and Speed")
pending("Specter: Life Drain Hit Point maximum", "reduce_max_hp runs only for a save action, not an attack roll")
pending("Specter: Incorporeal Movement", "moving through creatures and the force damage ending in an object")
pending("Giant Hyena: Rampage", "a Bonus Action after a Bloodied target (no actions yet)")
pending("Giant Octopus: Ink Cloud", "a Reaction to damage underwater that makes a Heavily Obscured cube")
pending("Giant Spider: Web", "a Dexterity save with Recharge 5-6 and a Restrained web")
pending("Giant Toad: Swallow", "swallowing a grappled creature, with acid each turn")
pending("Lion: Roar", "a Wisdom save with Frightened until the start of the lion's next turn")
pending("Swarm of Piranhas: Bites Advantage and Bloodied damage", "Advantage when the target is below full HP")

---------------------------------------------------------------- Dryad, Giant Eagle, Sphinx, Spy, Tiger

H.test("Dryad: Vine Lash reaches 10 feet", function()
    MK.fight("dryad", { hero_at = { 7, 5 }, hero_ac = 5 })
    H.rig({ { 19 }, { 1 } })
    local ok = rules.apply("m", { kind = "attack", attack = "vine_lash", target = "hero", mode = "melee" })
    t.ok(ok)
end)

H.test("Dryad: Vine Lash cannot reach 15 feet", function()
    MK.fight("dryad", { hero_at = { 8, 5 }, hero_ac = 5 })
    local ok = rules.apply("m", { kind = "attack", attack = "vine_lash", target = "hero", mode = "melee" })
    t.eq(ok, false)
end)

H.test("Giant Eagle: Resistance to Radiant damage halves it; Slashing is not resisted", function()
    MK.fight("giant_eagle")
    t.eq(damage.apply(H.ctx(), H.view("m"), { { type = "radiant", total = 8, faces = { 8 }, sides = 6 } }, {}).total, 4)
    t.eq(damage.apply(H.ctx(), H.view("m"),
        { { type = "slashing", total = 8, faces = { 8 }, sides = 6 } }, {}).total, 8)
end)

H.test("Sphinx of Wonder: Resistance to Radiant damage halves it", function()
    MK.fight("sphinx_of_wonder")
    t.eq(damage.apply(H.ctx(), H.view("m"), { { type = "radiant", total = 8, faces = { 8 }, sides = 8 } }, {}).total, 4)
end)

-- Burst of Ingenuity (sphinx p. 327): the sphinx "m" at (5, 5), its ally "pal" (a Bandit) at `pal_at`, the
-- hero at (4, 6); a Dexterity save with a rigged d20 of 10 and the feature granted by hand (H.feature).
local function burst_battle(pal_at)
    H.start({ heroes = { { id = "hero", col = 4, row = 6 } },
        monsters = { { id = "m", kind = "sphinx_of_wonder", col = 5, row = 5 },
            { id = "pal", kind = "bandit", col = pal_at[1], row = pal_at[2] } } })
end

local function dex_save(who)
    return saves.roll(H.ctx(), H.view(who or "pal"), "dex", 10, { reason = "test" }).total
end

local function burst_feature()
    H.feature("m", "burst_of_ingenuity", { uses = 2 })
    H.patch("m", "res", { reaction = 1 })
end

H.test("Burst of Ingenuity: adds 2 to a save of an ally within 30 feet, once per Reaction", function()
    burst_battle({ 4, 5 })
    H.patch("m", "res", { reaction = 0 })              -- the Bandit's own save, with no Burst: 10 + 1
    H.rig({ { 10 } })
    t.eq(dex_save(), 11)
    burst_feature()
    H.rig({ { 10 } })
    t.eq(dex_save(), 13)
    t.eq(features.left(H.view("m"), "burst_of_ingenuity"), 1)
end)

H.test("Burst of Ingenuity: no second use before the sphinx's Reaction returns; two uses per day", function()
    burst_battle({ 4, 5 })
    burst_feature()
    H.rig({ { 10 } })
    local first = dex_save()
    H.rig({ { 10 } })
    local second = dex_save()
    H.patch("m", "res", { reaction = 1 })
    H.rig({ { 10 } })
    local third = dex_save()
    H.patch("m", "res", { reaction = 1 })
    H.rig({ { 10 } })
    local fourth = dex_save()
    t.eq(first, second + 2)
    t.eq(third, second + 2)
    t.eq(fourth, second)
    t.eq(features.left(H.view("m"), "burst_of_ingenuity"), 0)
end)

H.test("Burst of Ingenuity: no bonus for an ally's roll 40 feet away", function()
    burst_battle({ 13, 5 })
    burst_feature()
    H.rig({ { 10 } })
    dex_save()
    t.eq(features.left(H.view("m"), "burst_of_ingenuity"), 2)
    t.eq(H.view("m").res.reaction, 1)
end)

H.test("Burst of Ingenuity: never for a foe's save, nor for an Initiative roll", function()
    burst_battle({ 4, 5 })
    burst_feature()
    H.rig({ { 10 } })
    dex_save("hero")
    H.rig({ { 10 }, { 10 } })                         -- one Initiative d20 per kind of monster
    require("rules.initiative").roll(H.ctx(), { H.view("m"), H.view("pal") }, {})
    t.eq(features.left(H.view("m"), "burst_of_ingenuity"), 2)
    t.eq(H.view("m").res.reaction, 1)
end)

H.test("Spy: Cunning Action takes Dash as a Bonus Action; a second Bonus Action is refused", function()
    MK.fight("spy")
    local ok = rules.apply("m", { kind = "dash", bonus_action = true })
    t.ok(ok)
    t.eq(rules.apply("m", { kind = "dash", bonus_action = true }), false)
end)

H.test("Spy: Hand Crossbow at 60 ft is beyond its 30 ft normal range: Disadvantage", function()
    MK.fight("spy", { hero_at = { 17, 5 }, hero_ac = 5 })
    H.rig({ { 19, 4 }, { 1 }, { 1, 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "hand_crossbow", target = "hero", mode = "ranged" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "disadvantage")
end)

H.test("Spy: Hand Crossbow at 25 ft is within its normal range", function()
    MK.fight("spy", { hero_at = { 10, 5 }, hero_ac = 5 })
    H.rig({ { 19 }, { 1 }, { 1, 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "hand_crossbow", target = "hero", mode = "ranged" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Tiger: Nimble Escape takes Disengage as a Bonus Action; a second Bonus Action is refused", function()
    MK.fight("tiger")
    t.ok(rules.apply("m", { kind = "disengage", bonus_action = true }))
    t.eq(rules.apply("m", { kind = "hide", bonus_action = true }), false)
end)

H.test("Goblin Boss: Nimble Escape takes Disengage as a Bonus Action, not Dash", function()
    MK.fight("goblin_boss")
    t.eq(rules.apply("m", { kind = "dash", bonus_action = true }), false)
    t.ok(rules.apply("m", { kind = "disengage", bonus_action = true }))
end)

H.test("Goblin Boss: Scimitar adds 1d4 Slashing only with Advantage (Vex on the hero)", function()
    MK.fight("goblin_boss", { hero_ac = 5 })
    H.give("hero", "vexed", { source = "m" })
    H.rig({ { 3, 17 }, { 6 }, { 4 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "scimitar", target = "hero", mode = "melee" })
    t.eq(H.named(events, "damage")[1].total, 12)
end)

H.test("Goblin Boss: Scimitar without Advantage deals only its 1d6 + 2", function()
    MK.fight("goblin_boss", { hero_ac = 5 })
    H.rig({ { 19 }, { 6 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "scimitar", target = "hero", mode = "melee" })
    t.eq(H.named(events, "damage")[1].total, 8)
end)

---------------------------------------------------------------- Brown Bear, Dire Wolf, Tiger, Bugbear (Prone riders)

-- A hit whose rider knocks the target Prone: a Medium hero is Prone, a Huge hero is not.
local function prone_on_hit(kind, attack, huge, dice)
    MK.fight(kind, { hero_ac = 5 })
    if huge then H.patch("hero", "info", { size = "huge" }) end
    H.rig({ { 19 }, table.unpack(dice) })
    rules.apply("m", { kind = "attack", attack = attack, target = "hero", mode = "melee" })
    return conditions.has(H.view("hero"), "prone")
end

H.test("Brown Bear: a Claw hit knocks a Medium target Prone", function()
    t.ok(prone_on_hit("brown_bear", "claw", false, { { 1 } }))
end)

H.test("Brown Bear: a Claw hit does not knock a Huge target Prone", function()
    t.eq(prone_on_hit("brown_bear", "claw", true, { { 1 } }), false)
end)

H.test("Dire Wolf: a Bite hit knocks a Medium target Prone", function()
    t.ok(prone_on_hit("dire_wolf", "bite", false, { { 1 } }))
end)

H.test("Dire Wolf: a Bite hit does not knock a Huge target Prone", function()
    t.eq(prone_on_hit("dire_wolf", "bite", true, { { 1 } }), false)
end)

H.test("Tiger: a Rend hit knocks a Medium target Prone", function()
    t.ok(prone_on_hit("tiger", "rend", false, { { 1, 1 } }))
end)

H.test("Tiger: a Rend hit does not knock a Huge target Prone", function()
    t.eq(prone_on_hit("tiger", "rend", true, { { 1, 1 } }), false)
end)

---------------------------------------------------------------- Giant Octopus, Giant Toad (Grappled riders)

-- A hit that grapples: a Medium hero is Grappled, a Large hero is not.
local function grapple_on_hit(kind, attack, large, dice)
    MK.fight(kind, { hero_ac = 5 })
    if large then H.patch("hero", "info", { size = "large" }) end
    H.rig({ { 19 }, table.unpack(dice) })
    rules.apply("m", { kind = "attack", attack = attack, target = "hero", mode = "melee" })
    return conditions.has(H.view("hero"), "grappled")
end

H.test("Giant Octopus: a Tentacles hit grapples a Medium target", function()
    t.ok(grapple_on_hit("giant_octopus", "tentacles", false, { { 1, 1 } }))
end)

H.test("Giant Octopus: a Tentacles hit does not grapple a Large target", function()
    t.eq(grapple_on_hit("giant_octopus", "tentacles", true, { { 1, 1 } }), false)
end)

H.test("Giant Toad: a Bite hit grapples a Medium target", function()
    t.ok(grapple_on_hit("giant_toad", "bite", false, { { 1 }, { 1, 1 } }))
end)

H.test("Giant Toad: a Bite hit does not grapple a Large target", function()
    t.eq(grapple_on_hit("giant_toad", "bite", true, { { 1 }, { 1, 1 } }), false)
end)

H.test("Giant Vulture: a Gouge hit Poisons the target until the end of its next turn", function()
    MK.fight("giant_vulture", { hero_ac = 5 })
    H.rig({ { 19 }, { 1, 1 } })
    rules.apply("m", { kind = "attack", attack = "gouge", target = "hero", mode = "melee" })
    t.ok(conditions.has(H.view("hero"), "poisoned"))
end)

H.test("Giant Vulture: a Gouge that misses does not Poison", function()
    MK.fight("giant_vulture", { hero_ac = 30 })
    H.rig({ { 1 } })
    rules.apply("m", { kind = "attack", attack = "gouge", target = "hero", mode = "melee" })
    t.eq(conditions.has(H.view("hero"), "poisoned"), false)
end)

H.test("Pirate: a Dagger thrown at 25 ft is beyond its 20 ft normal range: Disadvantage", function()
    MK.fight("pirate", { hero_at = { 10, 5 }, hero_ac = 5 })
    H.rig({ { 19, 4 }, { 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "dagger", target = "hero", mode = "ranged" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "disadvantage")
end)

H.test("Pirate: a Dagger thrown at 15 ft is within its normal range", function()
    MK.fight("pirate", { hero_at = { 8, 5 }, hero_ac = 5 })
    H.rig({ { 19 }, { 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "dagger", target = "hero", mode = "ranged" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Swarm of Piranhas: Resistance to Bludgeoning halves it; Fire is not resisted", function()
    MK.fight("swarm_of_piranhas")
    t.eq(damage.apply(H.ctx(), H.view("m"),
        { { type = "bludgeoning", total = 8, faces = { 8 }, sides = 8 } }, {}).total, 4)
    t.eq(damage.apply(H.ctx(), H.view("m"), { { type = "fire", total = 8, faces = { 8 }, sides = 8 } }, {}).total, 8)
end)

H.test("Specter: Sunlight Sensitivity gives Disadvantage on attack rolls in sunlight", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "specter", col = 5, row = 5 } }, lighting = "sunlight" })
    H.activate("m")
    H.rig({ { 3, 19 }, { 1, 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "life_drain", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "disadvantage")
end)

H.test("Specter: no Disadvantage out of sunlight", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "specter", col = 5, row = 5 } }, lighting = "bright" })
    H.activate("m")
    H.rig({ { 19 }, { 1, 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "life_drain", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Specter: Immunity to Necrotic damage and Resistance to Bludgeoning damage", function()
    MK.fight("specter")
    t.eq(damage.apply(H.ctx(), H.view("m"),
        { { type = "necrotic", total = 6, faces = { 6 }, sides = 6 } }, {}).total, 0)
    t.eq(damage.apply(H.ctx(), H.view("m"),
        { { type = "bludgeoning", total = 4, faces = { 4 }, sides = 4 } }, {}).total, 2)
end)

---------------------------------------------------------------- Ghoul Claw (p. 288)

H.test("Ghoul: Claw hit, a failed CON save (DC 10) Paralyzes the hero until the end of its next turn", function()
    MK.fight("ghoul", { hero_ac = 5 })
    H.rig({ { 15 }, { 2 }, { 3 } })                  -- attack d20, the claw's d4, the hero's save (3 + CON)
    local ok, events = rules.apply("m", { kind = "attack", attack = "claw", target = "hero", mode = "melee" })
    t.ok(ok, tostring(events))
    t.ok(H.view("hero").conditions.paralyzed ~= nil, "paralyzed")
end)

H.test("Ghoul: Claw, a successful save or an Undead target is not Paralyzed", function()
    MK.fight("ghoul", { hero_ac = 5 })
    H.rig({ { 15 }, { 2 }, { 18 } })
    rules.apply("m", { kind = "attack", attack = "claw", target = "hero", mode = "melee" })
    t.eq(H.view("hero").conditions.paralyzed, nil)
    H.start({ heroes = { { id = "hero", col = 1, row = 1 } }, monsters = {
        { id = "m", kind = "ghoul", col = 5, row = 5 }, { id = "z", kind = "zombie", col = 4, row = 5 } } })
    local zombie = H.view("z")
    zombie.info.side = "heroes"
    require("rules.state").put(zombie, "info")
    H.activate("m")
    H.rig({ { 19 }, { 2 } })
    rules.apply("m", { kind = "attack", attack = "claw", target = "z", mode = "melee" })
    t.eq(H.view("z").conditions.paralyzed, nil)
end)
