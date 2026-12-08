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

-- The stat-block actions run through rules.apply { kind = "monster_action" }; the damage is rolled first, then
-- each target's save (rules/monster_actions.lua).
H.test("Brass Dragon Wyrmling: Fire Breath, a failed Dexterity save takes 4d6 Fire, and Recharge 5-6 is spent", function()
    MK.fight("brass_dragon_wyrmling")
    local before = H.view("hero").health.hp
    H.rig({ { 6, 6, 6, 6 }, { 1 } })
    t.ok(rules.apply("m", { kind = "monster_action", action = "fire_breath", toward = { col = 1, row = 5 } }))
    t.eq(H.view("hero").health.hp, before - 24)
    t.eq(features.left(H.view("m"), "fire_breath"), 0)
    H.patch("m", "res", { action = 1 })
    t.eq(rules.apply("m", { kind = "monster_action", action = "fire_breath", toward = { col = 1, row = 5 } }), false)
end)

H.test("Brass Dragon Wyrmling: Sleep Breath, a failed Constitution save leaves the hero Incapacitated", function()
    MK.fight("brass_dragon_wyrmling")
    H.rig({ { 1 } })
    t.ok(rules.apply("m", { kind = "monster_action", action = "sleep_breath", toward = { col = 1, row = 5 } }))
    t.ok(conditions.has(H.view("hero"), "incapacitated"))
end)

H.test("Brass Dragon Wyrmling: Sleep Breath, a successful save leaves the hero as it was", function()
    MK.fight("brass_dragon_wyrmling")
    H.rig({ { 20 } })
    rules.apply("m", { kind = "monster_action", action = "sleep_breath", toward = { col = 1, row = 5 } })
    t.eq(conditions.has(H.view("hero"), "incapacitated"), false)
end)

H.test("Brass Dragon Wyrmling: Sleep Breath, a second failure leaves the hero Unconscious for 1 minute (p. 268)", function()
    MK.fight("brass_dragon_wyrmling")
    H.constant(1)
    t.ok(rules.apply("m", { kind = "monster_action", action = "sleep_breath", toward = { col = 1, row = 5 } }))
    H.activate("hero")
    require("rules.turn").finish(H.ctx(), "hero")
    t.eq(H.view("hero").conditions.incapacitated, nil, "the first effect ends with the turn")
    t.ok(conditions.has(H.view("hero"), "unconscious"), "the repeat save failed: Unconscious")
    t.eq(H.view("hero").conditions.unconscious.instances[1].ends,
        { at = "turn_start", of = "m", turn = H.view("m").res.turn_count + 10 }, "for 1 minute")
end)

H.test("Brass Dragon Wyrmling: Sleep Breath, a successful repeat save ends the effect with no Unconscious", function()
    MK.fight("brass_dragon_wyrmling")
    H.constant(1)
    rules.apply("m", { kind = "monster_action", action = "sleep_breath", toward = { col = 1, row = 5 } })
    H.activate("hero")
    H.constant(20)
    require("rules.turn").finish(H.ctx(), "hero")
    t.eq(conditions.has(H.view("hero"), "incapacitated"), false)
    t.eq(conditions.has(H.view("hero"), "unconscious"), false)
end)

H.test("Copper Dragon Wyrmling: Acid Breath, a failed Dexterity save takes 4d8 Acid", function()
    MK.fight("copper_dragon_wyrmling")
    local before = H.view("hero").health.hp
    H.rig({ { 8, 8, 8, 8 }, { 1 } })
    t.ok(rules.apply("m", { kind = "monster_action", action = "acid_breath", toward = { col = 1, row = 5 } }))
    t.eq(H.view("hero").health.hp, before - 32)
    t.eq(features.left(H.view("m"), "acid_breath"), 0)
end)

H.test("Copper Dragon Wyrmling: Slowing Breath, a failed save: no Reactions, half Speed, one action or Bonus Action, until the end of the target's next turn (p. 275)", function()
    MK.fight("copper_dragon_wyrmling")
    local speed = require("rules.movement").speed(H.view("hero"))
    H.rig({ { 1 } })
    local _, events = rules.apply("m", { kind = "monster_action", action = "slowing_breath", toward = { col = 1, row = 5 } })
    t.eq(H.named(events, "rider_not_modelled"), {})
    t.ok(conditions.has(H.view("hero"), "no_reactions"), "no Reactions")
    t.eq(require("rules.movement").speed(H.view("hero")), speed // 2, "Speed halved")
    t.ok(conditions.has(H.view("hero"), "one_action_or_bonus_action"), "one action or Bonus Action")
    H.activate("hero")
    require("rules.turn").finish(H.ctx(), "hero")
    t.eq(conditions.has(H.view("hero"), "no_reactions"), false, "ends at the end of the target's next turn")
    t.eq(require("rules.movement").speed(H.view("hero")), speed)
    t.eq(conditions.has(H.view("hero"), "one_action_or_bonus_action"), false)
end)

H.test("Copper Dragon Wyrmling: Slowing Breath, a successful save leaves the hero as it was", function()
    MK.fight("copper_dragon_wyrmling")
    H.rig({ { 20 } })
    rules.apply("m", { kind = "monster_action", action = "slowing_breath", toward = { col = 1, row = 5 } })
    t.eq(conditions.has(H.view("hero"), "no_reactions"), false)
    t.eq(conditions.has(H.view("hero"), "one_action_or_bonus_action"), false)
end)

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
pending("Dryad: Tree Stride", "a teleport between Large trees as a Bonus Action (no movement hook)")
pending("Harpy: Luring Song", "Charmed on Humanoids and Giants only, and the forced movement (no creature filter, no movement hook)")
pending("Imp: Invisibility", "a self-cast spell as an action (monster spell casting is only for spellcasting blocks)")
pending("Imp: Shape-Shift", "changing form and Speed")
pending("Quasit: Invisibility", "a self-cast spell as an action (monster spell casting is only for spellcasting blocks)")
pending("Quasit: Shape-Shift", "changing form and Speed")
pending("Specter: Incorporeal Movement", "moving through creatures and the force damage ending in an object (no movement hook)")
pending("Giant Hyena: Rampage", "a Bonus Action after a Bloodied target, then a move and a bite (no trigger hook)")
pending("Giant Octopus: Ink Cloud", "a Reaction to damage underwater that makes a Heavily Obscured cube (reactions do not pause on damage)")
pending("Giant Toad: Swallow", "swallowing a grappled creature, with acid each turn")
pending("Swarm of Piranhas: Bites Advantage", "Advantage when the target is below full HP (no roll-mode condition field)")

H.test("Dryad: Spellcasting, Druidcraft has no spell data (missing); Entangle is offered free and its per-day use is spent", function()
    MK.fight("dryad")
    t.eq(H.view("m").stats.spellcasting.missing, { "druidcraft" })
    t.ok(H.find(rules.legal_actions("m"), { kind = "cast", spell = "entangle", free = true }) ~= nil, "entangle offered")
    t.eq(features.left(H.view("m"), "spell_entangle"), 1)
    t.ok(rules.apply("m", { kind = "cast", spell = "entangle", free = true, point = { col = 2, row = 5 } }))
    t.eq(features.left(H.view("m"), "spell_entangle"), 0)
    H.patch("m", "res", { action = 1 })
    t.eq(H.find(rules.legal_actions("m"), { kind = "cast", spell = "entangle", free = true }), nil)
end)

H.test("Goblin Boss: Redirect Attack, a Reaction, moves an attack on it to an adjacent Medium ally", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "goblin_boss", col = 5, row = 5 }, { id = "pal", kind = "bandit", col = 5, row = 6 } } })
    H.activate("hero")
    t.ok(rules.apply("hero", { kind = "attack", attack = "unarmed_strike", target = "m", mode = "melee" }))
    local offer = H.find(rules.legal_actions("m"), { kind = "feature", feature = "redirect_attack", reaction = true })
    t.ok(offer ~= nil, "Redirect Attack offered")
    t.ok(rules.apply("m", { kind = "feature", feature = "redirect_attack", reaction = true }))
    t.eq(H.view("m").res.reaction, 0)
    t.eq(rules.pending(), nil)
end)

H.test("Goblin Boss: Redirect Attack needs its Reaction and an ally within 5 feet", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "goblin_boss", col = 5, row = 5 } } })
    H.activate("hero")
    t.ok(rules.apply("hero", { kind = "attack", attack = "unarmed_strike", target = "m", mode = "melee" }))
    t.eq(H.find(rules.legal_actions("m"), { kind = "feature", feature = "redirect_attack" }), nil)
end)

H.test("Hippogriff: Flyby, no Opportunity Attack when it moves out of the hero's reach", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "hippogriff", col = 5, row = 5 } } })
    t.eq(#require("rules.reactions").opportunity_offers(H.ctx(), H.view("m"), { col = 7, row = 5 }), 0)
end)

H.test("Pirate: Enthralling Panache, a failed Wisdom save leaves the hero Charmed", function()
    MK.fight("pirate")
    H.rig({ { 1 } })
    t.ok(rules.apply("m", { kind = "monster_action", action = "enthralling_panache", target = "hero" }))
    t.ok(conditions.has(H.view("hero"), "charmed"))
end)

H.test("Lion: Roar, a failed Wisdom save leaves a creature within 15 feet Frightened", function()
    MK.fight("lion", { hero_at = { 8, 5 } })
    H.rig({ { 1 } })
    t.ok(rules.apply("m", { kind = "monster_action", action = "roar", target = "hero" }))
    t.ok(conditions.has(H.view("hero"), "frightened"))
end)

H.test("Quasit: Rend's hit Poisons the hero", function()
    MK.fight("quasit", { hero_ac = 5 })
    H.rig({ { 19 }, { 1 } })
    rules.apply("m", { kind = "attack", attack = "rend", target = "hero", mode = "melee" })
    t.ok(conditions.has(H.view("hero"), "poisoned"))
end)

H.test("Quasit: Scare, 1/Day, a failed Wisdom save leaves the hero Frightened; the second use is refused", function()
    MK.fight("quasit")
    H.rig({ { 1 } })
    t.ok(rules.apply("m", { kind = "monster_action", action = "scare", target = "hero" }))
    t.ok(conditions.has(H.view("hero"), "frightened"))
    t.eq(features.left(H.view("m"), "scare"), 0)
    H.patch("m", "res", { action = 1 })
    t.eq(rules.apply("m", { kind = "monster_action", action = "scare", target = "hero" }), false)
end)

H.test("Quasit: Scare repeats the save at the end of the hero's turns, and after 1 minute it succeeds automatically (p. 317)", function()
    MK.fight("quasit")
    H.rig({ { 1 } })
    rules.apply("m", { kind = "monster_action", action = "scare", target = "hero" })
    local turn = H.view("m").res.turn_count
    local instance = H.view("hero").conditions.frightened.instances[1]
    t.eq(instance.save, { ability = "wis", dc = 10, at = "turn_end" })
    t.eq(instance.ends, { at = "turn_start", of = "m", turn = turn + 10 }, "1 minute")
    conditions.expire(H.ctx(), "turn_start", "m", turn + 10)
    t.eq(H.view("hero").conditions.frightened, nil, "ends by itself after 1 minute")
end)

H.test("Specter: Life Drain lowers the hero's Hit Point maximum by the damage taken", function()
    MK.fight("specter", { hero_ac = 5 })
    local before = H.view("hero").health.max
    H.rig({ { 19 }, { 1, 1 } })                    -- 2d6 = 2 Necrotic
    rules.apply("m", { kind = "attack", attack = "life_drain", target = "hero", mode = "melee" })
    t.eq(H.view("hero").health.max, before - 2)
end)

H.test("Giant Spider: Web, a failed Dexterity save Restrains the hero; Recharge 5-6 is spent", function()
    MK.fight("giant_spider")
    H.rig({ { 1 } })
    t.ok(rules.apply("m", { kind = "monster_action", action = "web", target = "hero" }))
    t.ok(conditions.has(H.view("hero"), "restrained"))
    t.eq(features.left(H.view("m"), "web"), 0)
    H.patch("m", "res", { action = 1 })
    t.eq(rules.apply("m", { kind = "monster_action", action = "web", target = "hero" }), false)
end)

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

H.test("Swarm of Piranhas: Bites do 2d4 + 3, or 1d4 + 3 once the swarm is Bloodied (p. 362)", function()
    MK.fight("swarm_of_piranhas", { hero_ac = 5 })
    H.rig({ { 19 }, { 4, 4 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "bites", target = "hero", mode = "melee" })
    t.eq(H.named(events, "damage")[1].total, 11)
    H.patch("m", "health", { hp = H.view("m").health.max // 2 })
    H.patch("m", "res", { action = 1 })
    H.rig({ { 19 }, { 4 } })
    _, events = rules.apply("m", { kind = "attack", attack = "bites", target = "hero", mode = "melee" })
    t.eq(H.named(events, "damage")[1].total, 7)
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
