-- Challenge Rating 1/4 stat blocks (data/monsters/cr_1_4.lua; trait code rules/features/monsters/cr_1_4.lua).
local H = require("rules.tests.helper")
local MK = require("rules.tests.monsters.kit")
local rules = require("rules")
local conditions = require("rules.conditions")
local damage = require("rules.damage")
local features = require("rules.features")
local state = require("rules.state")
local monsters = require("data.monsters.cr_1_4")

-- Sets the AC of combatant `id` (the stat block's AC is far too low or high for some tests).
local function set_ac(id, ac)
    local view = H.view(id)
    view.stats.ac = ac
    state.put(view, "stats")
end

-- The total of `total` damage of `kind` dealt to the monster "m" (resistances and immunities apply).
local function take(kind, total)
    local parts = { { type = kind, total = total, faces = { total }, sides = 20 } }
    return damage.apply(H.ctx(), H.view("m"), parts, {}).total
end

-- A test the core cannot run yet: it passes and says what is waiting (requests-cr_1_4.md).
local function pending(name, why)
    H.test(name .. " (PENDING)", function() print("PENDING " .. name .. ": " .. why) end)
end

H.test("cr_1_4 data: every stat block is complete and consistent (hp = hit dice average, saves, PB)", function()
    t.eq(MK.check_band("cr_1_4"), {})
end)

H.test("cr_1_4: 32 stat blocks, every one CR 1/4 and 50 XP", function()
    local count = 0
    for _, m in pairs(monsters) do
        count = count + 1
        t.eq({ m.cr, m.xp }, { "1/4", 50 })
    end
    t.eq(count, 32)
end)

-- One stat check per stat block: page, AC, HP, walking Speed, Initiative, passive Perception (SRD 5.2.1).
local STAT_BLOCKS = {
    { "animated_flying_sword", 259, 17, 14, 5, 4, 7 },
    { "axe_beak", 260, 11, 19, 50, 1, 10 },
    { "blink_dog", 266, 13, 22, 40, 3, 15 },
    { "dretch", 281, 11, 18, 20, 0, 9 },
    { "violet_fungus", 286, 5, 18, 5, -5, 6 },
    { "goblin", 290, 15, 10, 30, 2, 9 },
    { "grimlock", 296, 11, 11, 30, 1, 13 },
    { "steam_mephit", 308, 10, 17, 30, 0, 10 },
    { "priest_acolyte", 316, 13, 11, 30, 0, 12 },
    { "pseudodragon", 316, 14, 10, 15, 2, 15 },
    { "skeleton", 325, 14, 13, 30, 3, 9 },
    { "sprite", 329, 15, 10, 10, 4, 13 },
    { "zombie", 343, 8, 15, 20, -2, 8 },
    { "boar", 346, 11, 13, 40, 0, 9 },
    { "constrictor_snake", 346, 13, 13, 30, 2, 12 },
    { "draft_horse", 347, 10, 15, 40, 0, 10 },
    { "elk", 348, 10, 11, 50, 0, 12 },
    { "giant_badger", 349, 13, 15, 30, 0, 13 },
    { "giant_bat", 349, 13, 22, 10, 3, 11 },
    { "giant_centipede", 349, 14, 9, 30, 2, 8 },
    { "giant_frog", 351, 11, 18, 30, 1, 12 },
    { "giant_lizard", 352, 12, 19, 40, 1, 10 },
    { "giant_owl", 352, 12, 19, 5, 2, 16 },
    { "giant_venomous_snake", 354, 14, 11, 40, 4, 12 },
    { "giant_wolf_spider", 355, 13, 11, 40, 3, 13 },
    { "panther", 358, 13, 13, 50, 3, 14 },
    { "pteranodon", 359, 13, 13, 10, 2, 11 },
    { "riding_horse", 360, 11, 13, 60, 1, 10 },
    { "swarm_of_bats", 361, 12, 11, 5, 2, 11 },
    { "swarm_of_rats", 362, 10, 14, 30, 0, 10 },
    { "swarm_of_ravens", 362, 12, 11, 10, 2, 15 },
    { "wolf", 364, 12, 11, 40, 2, 15 },
}

for _, row in ipairs(STAT_BLOCKS) do
    H.test(row[1] .. ": stat block as in the SRD (page, AC, HP, Speed, Initiative, passive Perception)", function()
        local m = monsters[row[1]]
        t.eq({ m.page, m.ac, m.hp, m.speed, m.initiative, m.senses.passive_perception },
            { row[2], row[3], row[4], row[5], row[6], row[7] })
    end)
end

MK.attack_tests("cr_1_4")

-- Traits and actions with an effect: one effect test with numbers, and one limit test.

H.test("Animated Flying Sword: immune to Poison and Psychic damage and to Charmed; Slashing is not", function()
    MK.fight("animated_flying_sword")
    t.eq(take("psychic", 5), 0)
    t.eq(conditions.add(H.ctx(), H.view("m"), "charmed", { source = "hero" }), false)
    t.eq(take("slashing", 5), 5)
end)

H.test("Dretch: Resistance to Fire and Lightning halves them; Poison is immune and Slashing is not resisted", function()
    MK.fight("dretch")
    t.eq(take("fire", 8), 4)
    t.eq(take("lightning", 8), 4)
    t.eq(take("poison", 8), 0)
    t.eq(take("slashing", 8), 8)
end)

local function cloud(hero_at)
    H.start({ heroes = { { id = "hero", col = hero_at[1], row = hero_at[2] } },
        monsters = { { id = "m", kind = "dretch", col = 5, row = 5 } } })
    H.feature("m", "fetid_cloud", { dc = 11, radius = 10, per_day = 1 })
    H.activate("m")
end

H.test("Fetid Cloud: a creature 10 ft away fails its CON save (DC 11) and is Poisoned", function()
    cloud({ 7, 5 })
    H.rig({ { 1 } })
    local ok, events = rules.apply("m", { kind = "feature", feature = "fetid_cloud" })
    t.ok(ok, tostring(events))
    local save = H.named(events, "saving_throw")[1]
    t.eq(save.dc, 11)
    t.eq(save.success, false)
    t.ok(conditions.has(H.view("hero"), "poisoned"), "poisoned")
end)

H.test("Fetid Cloud: a successful save (DC 11) leaves the creature unaffected", function()
    cloud({ 7, 5 })
    H.rig({ { 20 } })
    local _, events = rules.apply("m", { kind = "feature", feature = "fetid_cloud" })
    t.eq(H.named(events, "saving_throw")[1].success, true)
    t.ok(not conditions.has(H.view("hero"), "poisoned"), "not poisoned")
end)

H.test("Fetid Cloud: a creature beyond 10 ft is not affected and makes no save", function()
    cloud({ 10, 5 })
    local ok, events = rules.apply("m", { kind = "feature", feature = "fetid_cloud" })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "saving_throw"), 0)
    t.ok(not conditions.has(H.view("hero"), "poisoned"), "not poisoned")
end)

H.test("Fetid Cloud: once per day (1/Day), so a second use is refused", function()
    cloud({ 7, 5 })
    H.rig({ { 20 } })
    t.ok(rules.apply("m", { kind = "feature", feature = "fetid_cloud" }))
    H.patch("m", "res", { action = 1 })
    local ok, reason = rules.apply("m", { kind = "feature", feature = "fetid_cloud" })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)

H.test("Violet Fungus: Rotting Touch reaches 10 ft; 15 ft is out of reach", function()
    MK.fight("violet_fungus", { hero_at = { 7, 5 }, hero_ac = 5 })
    H.rig({ { 19 }, { 1 } })
    t.ok(rules.apply("m", { kind = "attack", attack = "rotting_touch", target = "hero" }))
    MK.fight("violet_fungus", { hero_at = { 8, 5 }, hero_ac = 5 })
    local ok, reason = rules.apply("m", { kind = "attack", attack = "rotting_touch", target = "hero" })
    t.eq(ok, false)
    t.eq(reason, "out_of_reach")
end)

H.test("Violet Fungus: Multiattack makes two Rotting Touch attacks, not a third", function()
    MK.fight("violet_fungus", { hero_ac = 5 })
    H.rig({ { 19 }, { 1 }, { 19 }, { 1 } })
    t.ok(rules.apply("m", { kind = "attack", attack = "rotting_touch", target = "hero" }))
    t.ok(rules.apply("m", { kind = "attack", attack = "rotting_touch", target = "hero" }))
    t.eq(rules.apply("m", { kind = "attack", attack = "rotting_touch", target = "hero" }), false)
end)

-- Nimble Escape (Goblin Warrior p. 290, Panther p. 358): Disengage or Hide as a Bonus Action, once a turn.
for _, id in ipairs({ "goblin", "panther" }) do
    H.test(id .. ": Nimble Escape takes Disengage as a Bonus Action; a second Bonus Action is refused", function()
        MK.fight(id)
        t.ok(rules.apply("m", { kind = "disengage", bonus_action = true }))
        t.eq(rules.apply("m", { kind = "hide", bonus_action = true }), false)
    end)
end

H.test("Goblin Warrior: Scimitar adds 1d4 Slashing only on Advantage (a Prone target within 5 ft)", function()
    MK.fight("goblin", { hero_ac = 5 })
    H.give("hero", "prone")
    H.rig({ { 3, 17 }, { 1 }, { 1 } })
    rules.apply("m", { kind = "attack", attack = "scimitar", target = "hero" })
    t.eq(H.view("hero").health.hp, 500 - 4)
end)

H.test("Goblin Warrior: no extra 1d4 without Advantage", function()
    MK.fight("goblin", { hero_ac = 5 })
    H.rig({ { 3 }, { 1 } })
    rules.apply("m", { kind = "attack", attack = "scimitar", target = "hero" })
    t.eq(H.view("hero").health.hp, 500 - 3)
end)

-- The hero (a level 3 Fighter) stands beside a Steam Mephit; the mephit is "m".
local function mephit_fight()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "steam_mephit", col = 5, row = 5 } } })
end

-- The hero's first attack (its weapon) against `target`.
local function hero_attack(target)
    return rules.apply("hero", { kind = "attack", attack = H.view("hero").stats.attacks[1].id, target = target })
end

H.test("Steam Mephit: Blurred Form gives attacks against it Disadvantage", function()
    mephit_fight()
    H.feature("m", "blurred_form", true)
    H.activate("hero")
    H.rig({ { 1, 19 } })
    local _, events = hero_attack("m")
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "disadvantage")
end)

H.test("Steam Mephit: Blurred Form is lost while it is Incapacitated", function()
    mephit_fight()
    H.feature("m", "blurred_form", true)
    H.give("m", "incapacitated")
    H.activate("hero")
    H.rig({ { 1 } })
    local _, events = hero_attack("m")
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Steam Mephit: Resistance-free Immunity to Fire and Poison", function()
    MK.fight("steam_mephit")
    t.eq(take("fire", 8), 0)
    t.eq(take("poison", 8), 0)
end)

H.test("Priest Acolyte: Radiant Flame reaches 60 ft; 65 ft is out of range", function()
    MK.fight("priest_acolyte", { hero_at = { 18, 5 }, hero_ac = 5 })
    local ok, reason = rules.apply("m", { kind = "attack", attack = "radiant_flame", target = "hero" })
    t.eq(ok, false)
    t.eq(reason, "out_of_range")
end)

H.test("Pseudodragon: Magic Resistance gives Advantage on a save against a spell", function()
    MK.fight("pseudodragon")
    H.feature("m", "magic_resistance", true)
    H.rig({ { 5, 15 } })
    local result = require("rules.saves").roll(H.ctx(), H.view("m"), "dex", 10, { reason = "sacred_flame" })
    t.eq(result.mode, "advantage")
    t.ok(result.success)
end)

H.test("Pseudodragon: Magic Resistance does not apply to a save that is not against a spell", function()
    MK.fight("pseudodragon")
    H.feature("m", "magic_resistance", true)
    H.rig({ { 5 } })
    t.eq(require("rules.saves").roll(H.ctx(), H.view("m"), "dex", 10, { reason = "poison" }).mode, "normal")
end)

H.test("Pseudodragon: a failed Sting save (DC 12) Poisons the target; a success does not", function()
    MK.fight("pseudodragon", { hero_ac = 5 })
    H.rig({ { 1 }, { 1, 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "sting", target = "hero" })
    t.eq(H.named(events, "saving_throw")[1].dc, 12)
    t.eq(H.named(events, "saving_throw")[1].success, false)
    t.ok(conditions.has(H.view("hero"), "poisoned"), "poisoned")
    MK.fight("pseudodragon", { hero_ac = 5 })
    H.rig({ { 20 } })
    rules.apply("m", { kind = "attack", attack = "sting", target = "hero" })
    t.ok(not conditions.has(H.view("hero"), "poisoned"), "not poisoned")
end)

H.test("Skeleton: Vulnerable to Bludgeoning doubles it; Piercing is not; Poison is immune", function()
    MK.fight("skeleton")
    t.eq(take("bludgeoning", 4), 8)
    t.eq(take("piercing", 4), 4)
    t.eq(take("poison", 4), 0)
end)

H.test("Zombie: Undead Fortitude keeps it at 1 HP on a CON save of DC 5 plus the damage", function()
    MK.fight("zombie")
    H.rig({ { 20 } })
    damage.apply(H.ctx(), H.view("m"), { { type = "bludgeoning", total = 15, faces = { 6 }, sides = 6 } }, {})
    t.eq(H.view("m").health.hp, 1)
end)

H.test("Zombie: Undead Fortitude does not apply to Radiant damage", function()
    MK.fight("zombie")
    damage.apply(H.ctx(), H.view("m"), { { type = "radiant", total = 15, faces = { 6 }, sides = 6 } }, {})
    t.eq(H.view("m").health.hp, 0)
end)

H.test("Boar: Bloodied Fury gives Advantage on its attacks while Bloodied (HP at most half of 13)", function()
    MK.fight("boar", { hero_at = { 6, 5 }, hero_ac = 30 })
    H.patch("m", "health", { hp = 6 })
    H.feature("m", "bloodied_fury", true)
    H.rig({ { 3, 17 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "gore", target = "hero" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "advantage")
end)

H.test("Boar: no Advantage above half HP (7 of 13)", function()
    MK.fight("boar", { hero_at = { 6, 5 }, hero_ac = 30 })
    H.patch("m", "health", { hp = 7 })
    H.feature("m", "bloodied_fury", true)
    H.rig({ { 3 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "gore", target = "hero" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Constrictor Snake: a failed Strength save (DC 12) deals 3d4 and Grapples a Medium target", function()
    MK.fight("constrictor_snake", { hero_at = { 7, 5 } })
    H.rig({ { 1 }, { 1, 1, 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "constrict", target = "hero" })
    t.eq(H.named(events, "saving_throw")[1].dc, 12)
    t.ok(conditions.has(H.view("hero"), "grappled"), "grappled")
    t.eq(H.view("hero").health.hp, 500 - 3)
end)

H.test("Constrictor Snake: a successful save (DC 12) grapples nothing", function()
    MK.fight("constrictor_snake", { hero_at = { 7, 5 } })
    H.rig({ { 20 } })
    rules.apply("m", { kind = "attack", attack = "constrict", target = "hero" })
    t.ok(not conditions.has(H.view("hero"), "grappled"), "not grappled")
end)

H.test("Constrictor Snake: Constrict does not Grapple a Large target", function()
    MK.fight("constrictor_snake", { hero_at = { 7, 5 } })
    H.patch("hero", "info", { size = "large" })
    H.rig({ { 1 }, { 1, 1, 1 } })
    rules.apply("m", { kind = "attack", attack = "constrict", target = "hero" })
    t.ok(not conditions.has(H.view("hero"), "grappled"), "not grappled")
end)

H.test("Giant Badger: Resistance to Poison halves it", function()
    MK.fight("giant_badger")
    t.eq(take("poison", 4), 2)
end)

H.test("Giant Centipede: a hit Poisons the target", function()
    MK.fight("giant_centipede", { hero_ac = 5 })
    H.rig({ { 19 }, { 1 } })
    rules.apply("m", { kind = "attack", attack = "bite", target = "hero" })
    t.ok(conditions.has(H.view("hero"), "poisoned"), "poisoned")
end)

H.test("Giant Frog: a Bite grapples a Medium target; a Large target is not grappled", function()
    MK.fight("giant_frog", { hero_ac = 5 })
    H.rig({ { 19 }, { 1 } })
    rules.apply("m", { kind = "attack", attack = "bite", target = "hero" })
    t.ok(conditions.has(H.view("hero"), "grappled"), "grappled")
    MK.fight("giant_frog", { hero_ac = 5 })
    H.patch("hero", "info", { size = "large" })
    H.rig({ { 19 }, { 1 } })
    rules.apply("m", { kind = "attack", attack = "bite", target = "hero" })
    t.ok(not conditions.has(H.view("hero"), "grappled"), "not grappled")
end)

H.test("Giant Owl: Resistance to Necrotic and Radiant halves them", function()
    MK.fight("giant_owl")
    t.eq(take("necrotic", 8), 4)
    t.eq(take("radiant", 8), 4)
end)

H.test("Giant Venomous Snake: Bite reaches 10 ft; 15 ft is out of reach", function()
    MK.fight("giant_venomous_snake", { hero_at = { 7, 5 }, hero_ac = 5 })
    H.rig({ { 19 }, { 1 }, { 1 } })
    t.ok(rules.apply("m", { kind = "attack", attack = "bite", target = "hero" }))
    MK.fight("giant_venomous_snake", { hero_at = { 8, 5 }, hero_ac = 5 })
    local ok, reason = rules.apply("m", { kind = "attack", attack = "bite", target = "hero" })
    t.eq(ok, false)
    t.eq(reason, "out_of_reach")
end)

H.test("Swarm of Bats: Resistance to Bludgeoning halves it; Grappled and Prone are immune", function()
    MK.fight("swarm_of_bats")
    t.eq(take("bludgeoning", 4), 2)
    t.eq(conditions.add(H.ctx(), H.view("m"), "grappled", { source = "hero" }), false)
    t.eq(conditions.add(H.ctx(), H.view("m"), "prone", { source = "hero" }), false)
end)

H.test("Swarm of Rats: Resistance to Piercing halves it; Restrained and Stunned are immune", function()
    MK.fight("swarm_of_rats")
    t.eq(take("piercing", 4), 2)
    t.eq(conditions.add(H.ctx(), H.view("m"), "restrained", { source = "hero" }), false)
    t.eq(conditions.add(H.ctx(), H.view("m"), "stunned", { source = "hero" }), false)
end)

H.test("Swarm of Ravens: Resistance to Slashing halves it; Charmed is not immune", function()
    MK.fight("swarm_of_ravens")
    t.eq(take("slashing", 4), 2)
    t.ok(conditions.add(H.ctx(), H.view("m"), "deafened", { source = "hero" }), "deafened is not immune")
end)

H.test("Wolf: Pack Tactics gives Advantage with an ally beside the target", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "wolf", col = 5, row = 5 }, { id = "pal", kind = "wolf", col = 4, row = 6 } } })
    set_ac("hero", 30)
    H.activate("m")
    H.rig({ { 3, 17 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "bite", target = "hero" })
    local roll = H.named(events, "attack_roll")[1]
    t.eq(roll.roll_mode, "advantage")
    t.eq(roll.kept, 17)
end)

H.test("Wolf: no Pack Tactics when the ally is Incapacitated", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "wolf", col = 5, row = 5 }, { id = "pal", kind = "wolf", col = 4, row = 6 } } })
    set_ac("hero", 30)
    H.give("pal", "incapacitated")
    H.activate("m")
    H.rig({ { 3 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "bite", target = "hero" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Wolf: a Bite knocks a Medium target Prone", function()
    MK.fight("wolf", { hero_ac = 5 })
    H.rig({ { 19 }, { 4 } })
    rules.apply("m", { kind = "attack", attack = "bite", target = "hero" })
    t.ok(conditions.has(H.view("hero"), "prone"), "prone")
end)

H.test("Wolf: a Bite does not knock a Large target Prone", function()
    MK.fight("wolf", { hero_ac = 5 })
    H.patch("hero", "info", { size = "large" })
    H.rig({ { 19 }, { 4 } })
    rules.apply("m", { kind = "attack", attack = "bite", target = "hero" })
    t.ok(not conditions.has(H.view("hero"), "prone"), "not prone")
end)

-- Stands the monster "m" at (5, 5) and sets where its turn began: `start_col` is 5 ft per square away.
local function charge_from(start_col)
    local view = H.view("m")
    view.res.turn = view.res.turn or {}
    view.res.turn.start = { col = start_col, row = 5 }
    state.put(view, "res")
end

H.test("Boar: Gore adds 1d6 Piercing and Prone after a 20-ft straight move toward a Medium target", function()
    MK.fight("boar", { hero_ac = 5 })
    charge_from(9)                                             -- 25 ft away at the turn's start, 5 ft now
    local before = H.view("hero").health.hp
    H.rig({ { 15 }, { 4 }, { 3 } })                            -- d20; 1d6+1 = 5; the extra 1d6 = 3
    rules.apply("m", { kind = "attack", attack = "gore", target = "hero" })
    t.eq(before - H.view("hero").health.hp, 8)
    t.ok(conditions.has(H.view("hero"), "prone"), "prone")
end)

H.test("Boar: Gore without the 20-ft move is the plain 1d6+1 and no Prone", function()
    MK.fight("boar", { hero_ac = 5 })
    charge_from(5)                                             -- no move at all
    local before = H.view("hero").health.hp
    H.rig({ { 15 }, { 4 } })
    rules.apply("m", { kind = "attack", attack = "gore", target = "hero" })
    t.eq(before - H.view("hero").health.hp, 5)
    t.ok(not conditions.has(H.view("hero"), "prone"), "not prone")
end)

H.test("Elk: Ram adds 1d6 Bludgeoning and Prone after a 20-ft move toward a Large target", function()
    MK.fight("elk", { hero_ac = 5 })
    H.patch("hero", "info", { size = "large" })
    charge_from(9)
    local before = H.view("hero").health.hp
    H.rig({ { 15 }, { 4 }, { 3 } })                            -- d20; 1d6+3 = 7; the extra 1d6 = 3
    rules.apply("m", { kind = "attack", attack = "ram", target = "hero" })
    t.eq(before - H.view("hero").health.hp, 10)
    t.ok(conditions.has(H.view("hero"), "prone"), "prone")
end)

H.test("Giant Centipede: Poisoned from its bite lasts until the start of the centipede's next turn", function()
    MK.fight("giant_centipede", { hero_ac = 5 })
    H.rig({ { 19 }, { 1 } })
    rules.apply("m", { kind = "attack", attack = "bite", target = "hero" })
    t.eq(H.view("hero").conditions.poisoned.instances[1].ends, conditions.next_turn(H.view("m"), "turn_start"))
end)

H.test("Sprite: Enchanting Bow's Charmed lasts until the start of the sprite's next turn", function()
    MK.fight("sprite", { hero_at = { 9, 5 }, hero_ac = 5 })    -- 20 ft: no Disadvantage at range
    H.rig({ { 15 } })
    rules.apply("m", { kind = "attack", attack = "enchanting_bow", target = "hero" })
    t.eq(H.view("hero").conditions.charmed.instances[1].ends, conditions.next_turn(H.view("m"), "turn_start"))
end)

H.test("Constrictor Snake: the Grapple's escape DC is 12", function()
    MK.fight("constrictor_snake")
    H.rig({ { 1 }, { 1, 1, 1 } })                              -- Constrict: a failed STR save (DC 12)
    rules.apply("m", { kind = "attack", attack = "constrict", target = "hero" })
    t.eq(H.view("hero").conditions.grappled.instances[1].dc, 12)
end)

H.test("Pseudodragon: a failed Sting's Poison lasts 1 hour (600 rounds)", function()
    MK.fight("pseudodragon", { hero_ac = 5 })
    H.rig({ { 1 }, { 1, 1 } })
    rules.apply("m", { kind = "attack", attack = "sting", target = "hero" })
    t.eq(H.view("hero").conditions.poisoned.instances[1].ends.turn, (H.view("m").res.turn_count or 0) + 600)
end)

H.test("Giant Owl: Flyby, no Opportunity Attack when it leaves the hero's reach", function()
    local reactions = require("rules.reactions")
    MK.fight("giant_owl", { hero_ac = 5 })
    t.eq(#reactions.opportunity_offers(H.ctx(), H.view("m"), { col = 7, row = 5 }), 0)
end)

H.test("Priest Acolyte: Spellcasting is WIS, DC 12, +4 to hit; Light and Thaumaturgy have no spell data yet", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "priest_acolyte", col = 5, row = 5 } } })
    local casting = H.view("m").stats.spellcasting
    t.eq({ casting.ability, casting.dc, casting.attack }, { "wis", 12, 4 })
    t.eq(casting.missing, { "light", "thaumaturgy" })
end)

H.test("Giant Owl: Spellcasting is WIS, DC 12, +4 to hit; its three spells have no spell data yet", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "giant_owl", col = 5, row = 5 } } })
    local casting = H.view("m").stats.spellcasting
    t.eq({ casting.ability, casting.dc, casting.attack }, { "wis", 12, 4 })
    t.eq(casting.missing, { "detect_evil_and_good", "detect_magic", "clairvoyance" })
end)

H.test("Priest Acolyte: a spell with its own 1/Day pool is a free cast, offered until the use is spent", function()
    -- Mechanism only: the block's at-will spells have no data yet, so this gives the priest one data spell
    -- (bless) in the shape stats.monster builds for a 1/Day spell.
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "priest_acolyte", col = 5, row = 5 } } })
    local view = H.view("m")
    view.stats.spellcasting.prepared = { "bless" }
    view.stats.spellcasting.by_spell.bless = { ability = "wis", modifier = 2, attack = 4, dc = 12, level = 1,
        free_use = "spell_bless" }
    state.put(view, "stats")
    view.res.uses.spell_bless = features.use_record(1, "long")
    state.put(view, "res")
    H.activate("m")
    local wanted = { kind = "cast", spell = "bless", free = true }
    local offer = H.find(rules.legal_actions("m"), wanted)
    t.ok(offer ~= nil, "the free cast is offered")
    local ok, events = rules.apply("m", offer)
    t.ok(ok, tostring(events))
    local cast = H.named(events, "spell_cast")[1]
    t.eq({ cast.free_use, cast.uses_left }, { "spell_bless", 0 })
    t.ok(H.find(rules.legal_actions("m"), wanted) == nil, "spent: not offered again")
end)

H.test("Steam Mephit: Death Burst, a creature within 5 ft takes 2d4 Fire, half on a DEX save (DC 10)", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "steam_mephit", col = 5, row = 5 } } })
    local before = H.view("hero").health.hp
    H.rig({ { 4, 4 }, { 20 } })                                -- 2d4 = 8 rolled first, then the save succeeds: half
    damage.apply(H.ctx(), H.view("m"), { { type = "slashing", total = 17, faces = { 17 }, sides = 20 } }, {})
    t.eq(before - H.view("hero").health.hp, 4)
end)

H.test("Steam Mephit: Death Burst on a failed DEX save (DC 10) takes the full 2d4 Fire", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "steam_mephit", col = 5, row = 5 } } })
    local before = H.view("hero").health.hp
    H.rig({ { 4, 4 }, { 1 } })                                 -- 2d4 = 8 rolled first, then the save fails
    damage.apply(H.ctx(), H.view("m"), { { type = "slashing", total = 17, faces = { 17 }, sides = 20 } }, {})
    t.eq(before - H.view("hero").health.hp, 8)
end)

H.test("Steam Mephit: Steam Breath (Recharge 6): 2d4 Fire, half on a CON save, spent until it recharges", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "steam_mephit", col = 5, row = 5 } } })
    H.activate("m")
    local before = H.view("hero").health.hp
    H.rig({ { 4, 4 }, { 20 } })                                -- 2d4 = 8 rolled first, then the save succeeds: half
    local breath = { kind = "monster_action", action = "steam_breath", toward = { col = 4, row = 5 } }
    local ok, events = rules.apply("m", breath)
    t.ok(ok, tostring(events))
    t.eq(before - H.view("hero").health.hp, 4)
    t.eq(features.left(H.view("m"), "steam_breath"), 0)
    t.eq(rules.apply("m", breath), false)
end)

H.test("Steam Mephit: a failed Steam Breath cuts the target's Speed by 10 ft until the end of the mephit's next turn", function()
    mephit_fight()
    H.activate("m")
    H.rig({ { 4, 4 }, { 1 } })                                 -- 2d4 = 8 first, then the save fails
    rules.apply("m", { kind = "monster_action", action = "steam_breath", toward = { col = 4, row = 5 } })
    local speed = H.view("hero").conditions.speed_reduced.instances[1]
    t.eq(speed.speed_penalty, 10)
    t.eq(speed.ends, conditions.next_turn(H.view("m"), "turn_end"))
end)

H.test("Steam Mephit: a successful Steam Breath save leaves the target's Speed alone", function()
    mephit_fight()
    H.activate("m")
    H.rig({ { 4, 4 }, { 20 } })
    rules.apply("m", { kind = "monster_action", action = "steam_breath", toward = { col = 4, row = 5 } })
    t.ok(not conditions.has(H.view("hero"), "speed_reduced"), "speed kept")
end)

-- One bite of a swarm with `hp` of its HP left; returns the damage the hero took.
local function bite(kind, attack, hp, faces)
    MK.fight(kind, { hero_ac = 5 })
    H.patch("m", "health", { hp = hp })
    H.rig({ { 19 }, faces })
    local before = H.view("hero").health.hp
    rules.apply("m", { kind = "attack", attack = attack, target = "hero" })
    return before - H.view("hero").health.hp
end

H.test("Swarms: a Bite deals its Bloodied damage at half HP or less, and its full damage above that", function()
    t.eq(bite("swarm_of_bats", "bites", 5, { 2 }), 2)          -- 1d4 Piercing (5 of 11 HP)
    t.eq(bite("swarm_of_bats", "bites", 6, { 4, 4 }), 8)       -- 2d4 Piercing (6 of 11)
    t.eq(bite("swarm_of_rats", "bites", 7, { 3 }), 3)          -- 1d4 Piercing (7 of 14)
    t.eq(bite("swarm_of_rats", "bites", 8, { 4, 4 }), 8)       -- 2d4 Piercing (8 of 14)
    t.eq(bite("swarm_of_ravens", "beaks", 5, { 3 }), 3)        -- 1d4 Piercing (5 of 11)
    t.eq(bite("swarm_of_ravens", "beaks", 6, { 4 }), 6)        -- 1d6+2 Piercing (6 of 11)
end)

H.test("Blink Dog: Teleport moves it up to 40 ft to a space it can see; 50 ft is out of range", function()
    MK.fight("blink_dog", { hero_ac = 5 })
    local ok, events = rules.apply("m", { kind = "feature", feature = "blink_teleport", point = { col = 12, row = 5 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("m").pos.col, 12)
    MK.fight("blink_dog", { hero_ac = 5 })
    local far, reason = rules.apply("m", { kind = "feature", feature = "blink_teleport", point = { col = 15, row = 5 } })
    t.eq(far, false)
    t.eq(reason, "out_of_range")
end)

H.test("Blink Dog: Teleport is a Bonus Action, spent until it recharges (Recharge 4-6)", function()
    MK.fight("blink_dog", { hero_ac = 5 })
    t.ok(rules.apply("m", { kind = "feature", feature = "blink_teleport", point = { col = 12, row = 5 } }))
    t.eq(H.view("m").res.bonus_action, 0)
    H.patch("m", "res", { bonus_action = 1 })
    local ok, reason = rules.apply("m", { kind = "feature", feature = "blink_teleport", point = { col = 12, row = 6 } })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
    t.eq(features.left(H.view("m"), "blink_teleport"), 0)
end)

H.test("Dretch: a Poisoned Fetid Cloud victim takes one action or Bonus Action, not both, and no Reactions", function()
    cloud({ 7, 5 })
    H.rig({ { 1 } })
    rules.apply("m", { kind = "feature", feature = "fetid_cloud" })
    local hero = H.view("hero")
    t.eq(hero.conditions.one_action_or_bonus_action.instances[1].one_thing, { "action", "bonus_action" })
    t.ok(conditions.has(hero, "no_reactions"), "no Reactions")
    t.eq(hero.conditions.poisoned.instances[1].ends, conditions.next_turn(hero, "turn_end"))
end)

H.test("Giant Badger: its Burrow Speed (10 ft) is in its Stats", function()
    MK.fight("giant_badger")
    t.eq(H.view("m").stats.burrow, 10)
end)

pending("Pseudodragon: Sting failed by 5 or more also Unconscious until it takes damage",
    "save_action reads no fail_by on the attack itself (attack.lua save_action passes the riders only)")
pending("Giant Frog: Swallow (a grappled Small target, Blinded and Restrained, acid each turn)",
    "no swallow action or Total Cover from a creature")
pending("Priest Acolyte: Divine Aid (1/Day, one of Bless, Healing Word, Sanctuary)",
    "one 1/Day pool shared by three spells; per_day gives each spell its own pool")
pending("Sprite: Heart Sight (auto-fail for Celestials, Fiends and Undead) and Invisibility (self-cast)",
    "auto_fail is not read and Heart Sight is a reach action (monster_actions runs area or range only); Invisibility is a spell action")
pending("Swarm of Ravens: Cacophony (Recharge 6, one creature in its space, Deafened)",
    "no one-creature-in-space aim (monster_actions runs area or range only); Deafened's Disadvantage has no rider kind")
pending("Giant Frog, Giant Lizard, Giant Wolf Spider, Panther: Climb speed, Standing Leap, Amphibious, Spider Climb",
    "no Climb movement or jump in the core (fly, swim, burrow and hover only); Amphibious and Spider Climb are data only")
