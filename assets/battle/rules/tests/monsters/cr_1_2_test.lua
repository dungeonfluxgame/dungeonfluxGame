-- Challenge Rating 1/2 stat blocks (data/monsters/cr_1_2.lua; trait code rules/features/monsters/cr_1_2.lua).
local H = require("rules.tests.helper")
local MK = require("rules.tests.monsters.kit")
local rules = require("rules")
local state = require("rules.state")
local damage = require("rules.damage")
local saves = require("rules.saves")
local reactions = require("rules.reactions")
local stats = require("rules.stats")

local DATA = require("data.monsters.cr_1_2")

-- Takes a trait's feature away from a combatant (its stat block gives it when the battle begins).
local function without(id, trait)
    local view = H.view(id)
    view.stats.features[trait] = nil
    state.put(view, "stats")
end

-- A pending test: the core lacks what it needs (requests-cr_1_2.md); it passes until the core has it.
local function pending(what)
    print("PENDING " .. what)
end

---------------------------------------------------------------- the band

H.test("cr_1_2 data: every stat block is complete and consistent (hp = hit dice average, saves, PB)", function()
    t.eq(MK.check_band("cr_1_2"), {})
end)

H.test("cr_1_2: 27 stat blocks, all CR 1/2 and 100 XP", function()
    local count = 0
    for _, monster in pairs(DATA) do
        count = count + 1
        t.eq(monster.cr, "1/2")
        t.eq(monster.xp, 100)
    end
    t.eq(count, 27)
end)

MK.attack_tests("cr_1_2")

-- Numbers from the stat blocks (SRD 5.2.1): AC, HP, walking Speed, Initiative, passive Perception.
local STAT_ROWS = {
    { "cockatrice", 11, 22, 20, 1, 11 },
    { "darkmantle", 11, 22, 10, 3, 10 },
    { "gnoll_warrior", 15, 27, 30, 1, 10 },
    { "gray_ooze", 9, 22, 10, -2, 8 },
    { "hobgoblin_warrior", 18, 11, 30, 3, 10 },
    { "magmin", 14, 13, 30, 2, 10 },
    { "dust_mephit", 12, 17, 30, 2, 12 },
    { "ice_mephit", 11, 21, 30, 1, 12 },
    { "magma_mephit", 11, 18, 30, 1, 10 },
    { "rust_monster", 14, 33, 40, 1, 11 },
    { "sahuagin_warrior", 12, 22, 30, 0, 15 },
    { "satyr", 13, 31, 40, 3, 12 },
    { "scout", 13, 16, 30, 2, 15 },
    { "shadow", 12, 27, 40, 2, 10 },
    { "warhorse_skeleton", 13, 22, 60, 1, 9 },
    { "tough", 12, 32, 30, 1, 10 },
    { "troll_limb", 13, 14, 20, 1, 9 },
    { "worg", 13, 26, 50, 1, 14 },
    { "ape", 12, 19, 30, 2, 13 },
    { "black_bear", 11, 19, 30, 1, 15 },
    { "crocodile", 12, 13, 20, 0, 10 },
    { "giant_goat", 11, 19, 40, 1, 13 },
    { "giant_seahorse", 14, 16, 5, 1, 11 },
    { "giant_wasp", 13, 22, 10, 2, 10 },
    { "reef_shark", 12, 22, 5, 2, 12 },
    { "swarm_of_insects", 11, 19, 20, 1, 8 },
    { "warhorse", 11, 19, 60, 1, 11 },
}

for _, row in ipairs(STAT_ROWS) do
    H.test(row[1] .. ": stat block numbers (AC, HP, Speed, Initiative, passive Perception)", function()
        local built = stats.monster(row[1])
        t.eq({ built.ac, DATA[row[1]].hp, built.speed, built.initiative, built.senses.passive_perception },
            { row[2], row[3], row[4], row[5], row[6] })
    end)
end

---------------------------------------------------------------- core traits and attacks

H.test("Hobgoblin Warrior: Pack Tactics gives Advantage with an ally beside the target", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "hobgoblin_warrior", col = 5, row = 5 },
        { id = "pal", kind = "hobgoblin_warrior", col = 4, row = 6 } } })
    H.activate("m")
    H.rig({ { 3, 17 }, { 4, 6 } })                 -- two d20s (Advantage), then the longsword's 2d10
    local _, events = rules.apply("m", { kind = "attack", attack = "longsword", target = "hero" })
    local roll = H.named(events, "attack_roll")[1]
    t.eq(roll.roll_mode, "advantage")
    t.eq(roll.kept, 17)
end)

H.test("Hobgoblin Warrior: no Pack Tactics when the ally is Incapacitated", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "hobgoblin_warrior", col = 5, row = 5 },
        { id = "pal", kind = "hobgoblin_warrior", col = 4, row = 6 } } })
    H.give("pal", "incapacitated")
    H.activate("m")
    H.rig({ { 3 }, { 4, 6 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "longsword", target = "hero" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Hobgoblin Warrior: a Longbow with no arrow left cannot shoot (20 arrows at the start)", function()
    MK.fight("hobgoblin_warrior")
    H.patch("m", "res", { ammunition = { arrow = 0 } })
    local ok, reason = rules.apply("m", { kind = "attack", attack = "longbow", target = "hero", mode = "ranged" })
    t.eq(ok, false)
    t.eq(reason, "no_ammunition")
end)

H.test("Scout: Multiattack makes two attacks in any combination, then the Attack action is spent", function()
    MK.fight("scout")
    H.constant(3)                                  -- every d20 misses
    t.ok((rules.apply("m", { kind = "attack", attack = "shortsword", target = "hero" })))
    t.ok((rules.apply("m", { kind = "attack", attack = "longbow", target = "hero", mode = "ranged" })))
    local ok = rules.apply("m", { kind = "attack", attack = "shortsword", target = "hero" })
    t.eq(ok, false)
end)

for _, kind in ipairs({ "sahuagin_warrior", "ape", "black_bear" }) do
    H.test(kind .. ": Multiattack makes its listed attacks, then no more in that Attack action", function()
        local multiattack = DATA[kind].multiattack
        MK.fight(kind)
        H.constant(3)                              -- every d20 misses
        for _ = 1, multiattack.count do
            t.ok((rules.apply("m", { kind = "attack", attack = multiattack.attacks[1], target = "hero" })))
        end
        t.eq(rules.apply("m", { kind = "attack", attack = multiattack.attacks[1], target = "hero" }), false)
    end)
end

H.test("Crocodile: a Bite grapples a Medium target and Restrains it", function()
    MK.fight("crocodile", { hero_ac = 5 })
    H.rig({ { 15 }, { 5 } })                       -- hits; 1d8 + 2
    local ok = rules.apply("m", { kind = "attack", attack = "bite", target = "hero" })
    t.ok(ok)
    t.ok(H.view("hero").conditions.grappled ~= nil)
    t.ok(H.view("hero").conditions.restrained ~= nil)
end)

H.test("Troll Limb: Regeneration restores 5 Hit Points at the start of its turn", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "troll_limb", col = 5, row = 5 } } })
    H.patch("m", "health", { hp = 4 })
    H.activate("m")
    t.eq(H.view("m").health.hp, 9)
end)

H.test("Troll Limb: Regeneration stops at its Hit Point maximum (14)", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "troll_limb", col = 5, row = 5 } } })
    H.patch("m", "health", { hp = 13 })
    H.activate("m")
    t.eq(H.view("m").health.hp, 14)
end)

H.test("Troll Limb: Acid damage stops Regeneration on its next turn only", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "troll_limb", col = 5, row = 5 } } })
    H.patch("m", "health", { hp = 4 })
    damage.apply(H.ctx(), H.view("m"), { { type = "acid", total = 2, faces = { 2 }, sides = 6 } }, {})
    t.eq(H.view("m").health.hp, 2)
    H.activate("m")
    t.eq(H.view("m").health.hp, 2)
    H.activate("m")
    t.eq(H.view("m").health.hp, 7)
end)

H.test("Satyr: Mockery, a failed Wisdom save (DC 12) takes 1d6+2 Psychic; a success takes nothing", function()
    MK.fight("satyr")
    H.rig({ { 1 }, { 6 } })                        -- the save fails, then 1d6
    t.ok((rules.apply("m", { kind = "attack", attack = "mockery", target = "hero" })))
    t.eq(H.view("hero").health.hp, 500 - 8)
    MK.fight("satyr")
    H.rig({ { 20 } })                              -- the save succeeds
    t.ok((rules.apply("m", { kind = "attack", attack = "mockery", target = "hero" })))
    t.eq(H.view("hero").health.hp, 500)
end)

H.test("Satyr: Mockery reaches 90 ft and no farther", function()
    H.start({ heroes = { { id = "hero", col = 1, row = 5 } },
        monsters = { { id = "m", kind = "satyr", col = 20, row = 5 } } })
    H.activate("m")
    local ok, reason = rules.apply("m", { kind = "attack", attack = "mockery", target = "hero" })
    t.eq(ok, false)
    t.eq(reason, "out_of_reach")
end)

---------------------------------------------------------------- traits that change a fight (features)

H.test("Sahuagin Warrior: Blood Frenzy gives Advantage against a creature below its Hit Points", function()
    MK.fight("sahuagin_warrior", { hero_ac = 5 })
    H.patch("hero", "health", { hp = 400 })
    H.rig({ { 3, 17 }, { 4 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "claw", target = "hero" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "advantage")
end)

H.test("Sahuagin Warrior: no Blood Frenzy against a creature at its full Hit Points", function()
    MK.fight("sahuagin_warrior", { hero_ac = 5 })
    H.rig({ { 3 }, { 4 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "claw", target = "hero" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

local function shadow_start(light)
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "shadow", col = 5, row = 5 } }, lighting = light })
    H.activate("m")
end

H.test("Shadow: Sunlight Weakness gives Disadvantage on its attack roll in sunlight", function()
    shadow_start("sunlight")
    H.rig({ { 17, 16 }, { 4 } })                   -- two d20s (Disadvantage), then 1d6 + 2
    local _, events = rules.apply("m", { kind = "attack", attack = "draining_swipe", target = "hero" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "disadvantage")
end)

H.test("Shadow: Sunlight Weakness gives Disadvantage on a saving throw in sunlight", function()
    shadow_start("sunlight")
    H.rig({ { 15, 16 } })
    t.eq(saves.roll(H.ctx(), H.view("m"), "dex", 10, { reason = "test" }).mode, "disadvantage")
end)

H.test("Shadow: no Sunlight Weakness in bright light", function()
    shadow_start("bright")
    H.rig({ { 3 }, { 4 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "draining_swipe", target = "hero" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

-- Death Burst: a creature knocked to 0 Hit Points by the damage below bursts once; the burst is rolled
-- once, each creature in the radius saves, and a successful save halves it.
local function burst_start(kind, heroes)
    H.start({ heroes = heroes, monsters = { { id = "m", kind = kind, col = 5, row = 5 } } })
    H.patch("m", "health", { hp = 1 })
end

local function strike(total)
    damage.apply(H.ctx(), H.view("m"), { { type = "slashing", total = total, faces = { total }, sides = 6 } },
        { source = "hero" })
end

local NEAR_FAR = { { id = "hero", col = 4, row = 5 }, { id = "near", col = 5, row = 6 },
    { id = "far", col = 12, row = 5 } }

H.test("Dust Mephit: Death Burst, 2d4 to each creature within 5 ft on a failed Dex save", function()
    burst_start("dust_mephit", NEAR_FAR)
    local hero, near, far = H.view("hero").health.hp, H.view("near").health.hp, H.view("far").health.hp
    H.rig({ { 4, 4 }, { 1 }, { 1 } })              -- the burst's 2d4 once, then each save fails
    strike(3)
    t.ok(H.view("m").conditions.dead ~= nil)
    t.eq(H.view("hero").health.hp, hero - 8)
    t.eq(H.view("near").health.hp, near - 8)
    t.eq(H.view("far").health.hp, far)
end)

H.test("Dust Mephit: Death Burst halves on a successful Dex save", function()
    burst_start("dust_mephit", NEAR_FAR)
    local hero, near = H.view("hero").health.hp, H.view("near").health.hp
    H.rig({ { 4, 4 }, { 20 }, { 20 } })
    strike(3)
    t.eq(H.view("hero").health.hp, hero - 4)
    t.eq(H.view("near").health.hp, near - 4)
end)

H.test("Dust Mephit: no Death Burst while the hit leaves it above 0 Hit Points", function()
    burst_start("dust_mephit", NEAR_FAR)
    H.patch("m", "health", { hp = 17 })
    local hero = H.view("hero").health.hp
    strike(3)
    t.eq(H.view("m").conditions.dead, nil)
    t.eq(H.view("hero").health.hp, hero)
end)

H.test("Magmin: Death Burst reaches 10 ft (2d6 Fire) and not 25 ft", function()
    burst_start("magmin", { { id = "near", col = 7, row = 5 }, { id = "far", col = 10, row = 5 } })
    local near, far = H.view("near").health.hp, H.view("far").health.hp
    H.rig({ { 6, 6 }, { 1 } })                     -- 2d6 = 12 Fire, one save fails
    strike(3)
    t.eq(H.view("near").health.hp, near - 12)
    t.eq(H.view("far").health.hp, far)
end)

H.test("Giant Wasp: Flyby, no Opportunity Attack when it moves out of the hero's reach", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "giant_wasp", col = 5, row = 5 } } })
    t.eq(#reactions.opportunity_offers(H.ctx(), H.view("m"), { col = 7, row = 5 }), 0)
end)

H.test("Giant Wasp: without Flyby the hero gets an Opportunity Attack as it leaves", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "giant_wasp", col = 5, row = 5 } } })
    without("m", "flyby")
    t.eq(#reactions.opportunity_offers(H.ctx(), H.view("m"), { col = 7, row = 5 }), 1)
end)

H.test("Giant Wasp: Flyby does not stop an Opportunity Attack when the hero moves away from it", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "giant_wasp", col = 5, row = 5 } } })
    t.eq(#reactions.opportunity_offers(H.ctx(), H.view("hero"), { col = 2, row = 5 }), 1)
end)

-- The first weapon attack of a combatant (melee, or ranged) that is not a save.
local function weapon_attack(id, melee)
    for _, entry in ipairs(H.view(id).stats.attacks) do
        if not entry.save and not entry.natural and ((melee and entry.melee) or (not melee and entry.ranged)) then
            return entry
        end
    end
end

H.test("Gray Ooze: Corrosive Form, a melee hit on it deals 1d8 Acid to the attacker", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "gray_ooze", col = 5, row = 5 } } })
    H.activate("hero")
    local entry = weapon_attack("hero", true)
    H.constant(15)                                 -- a hit on AC 8 that is not a critical
    local before = H.view("hero").health.hp
    t.ok((rules.apply("hero", { kind = "attack", attack = entry.id, target = "m", mode = "melee" })))
    t.eq(H.view("hero").health.hp, before - 8)
end)

H.test("Gray Ooze: Corrosive Form does not follow a ranged hit", function()
    H.start({ heroes = { { id = "hero", col = 3, row = 5 } },
        monsters = { { id = "m", kind = "gray_ooze", col = 5, row = 5 } } })
    H.activate("hero")
    local entry = weapon_attack("hero", false)
    H.constant(15)
    local before = H.view("hero").health.hp
    t.ok((rules.apply("hero", { kind = "attack", attack = entry.id, target = "m", mode = "ranged" })))
    t.eq(H.view("hero").health.hp, before)
end)

---------------------------------------------------------------- spellcasting, breaths, charges and riders

local features = require("rules.features")
local spells = require("rules.spells")

-- The free casts of `spell` that `id` is offered now.
local function free_casts(id, spell)
    local out = {}
    for _, option in ipairs(spells.options(H.ctx(), H.view(id))) do
        if option.kind == "cast" and option.spell == spell and option.free then out[#out + 1] = option end
    end
    return out
end

-- The offer of stat-block action `action` that reaches a foe (the first aim that catches the hero).
local function action_offer(id, action)
    for _, option in ipairs(require("rules.actions").legal(H.ctx(), H.view(id))) do
        if option.kind == "monster_action" and option.action == action and option.foes and #option.foes > 0 then
            return option
        end
    end
end

-- Recharge 6: refused until a 6 is rolled at the start of the monster's turn.
local function recharge_six(id, option)
    t.eq(select(2, rules.apply(id, option)), "recharging")
    H.rig({ { 5 } })
    H.activate(id)
    t.eq(features.left(H.view(id), option.action), 0, "a 5 does not recharge it")
    H.rig({ { 6 } })
    H.activate(id)
    t.eq(features.left(H.view(id), option.action), 1, "a 6 recharges it")
end

-- A charge: the Large monster starts at `from` and closes on the hero at (7, 5).
local function charge_fight(kind, from, to)
    H.start({ heroes = { { id = "hero", col = 7, row = 5 } },
        monsters = { { id = "m", kind = kind, col = from, row = 5 } } })
    H.patch("hero", "health", { hp = 500, max = 500 })
    local view = H.view("hero")
    view.stats.ac = 5
    state.put(view, "stats")
    H.activate("m")
    H.place("m", to, 5)
end

H.test("Dust Mephit: Sleep (1/Day) is a free cast at DC 10, and its one use is spent", function()
    MK.fight("dust_mephit")
    t.eq(H.view("m").stats.spellcasting.dc, 10)
    t.eq(#free_casts("m", "sleep"), 1)
    t.ok(rules.apply("m", { kind = "cast", spell = "sleep", free = true, point = { col = 4, row = 5 } }))
    t.eq(features.left(H.view("m"), "spell_sleep"), 0)
    t.eq(#free_casts("m", "sleep"), 0)
end)

H.test("Ice Mephit: Fog Cloud (1/Day) is a free cast at DC 11 with no components, and its use is spent", function()
    MK.fight("ice_mephit")
    t.eq(H.view("m").stats.spellcasting.dc, 11)
    t.eq(#free_casts("m", "fog_cloud"), 1)
    t.ok(rules.apply("m", { kind = "cast", spell = "fog_cloud", free = true, point = { col = 4, row = 5 } }))
    t.eq(features.left(H.view("m"), "spell_fog_cloud"), 0)
    t.eq(#free_casts("m", "fog_cloud"), 0)
end)

H.test("Dust Mephit: Blinding Breath (Recharge 6), a failed Dex save (DC 10) Blinds the hero", function()
    MK.fight("dust_mephit")
    H.rig({ { 2 } })                               -- Dex save: 2 + 1 = 3 < 10
    local breath = action_offer("m", "blinding_breath")
    t.ok(rules.apply("m", breath))
    t.ok(H.view("hero").conditions.blinded ~= nil)
    recharge_six("m", breath)
end)

H.test("Ice Mephit: Frost Breath (Recharge 6), a failed Con save (DC 10) takes 3d4 Cold", function()
    MK.fight("ice_mephit")
    H.rig({ { 4, 4, 4 }, { 2 } })                  -- 3d4 first, then Con: 2 + 4 = 6 < 10
    local breath = action_offer("m", "frost_breath")
    local ok, events = rules.apply("m", breath)
    t.ok(ok)
    t.eq(H.named(events, "damage")[1].total, 12)
    t.eq(H.view("hero").health.hp, 500 - 12)
    recharge_six("m", breath)
end)

H.test("Magma Mephit: Fire Breath (Recharge 6), a failed Dex save (DC 11) takes 2d6 Fire", function()
    MK.fight("magma_mephit")
    H.rig({ { 3, 4 }, { 2 } })                     -- 2d6 first, then Dex: 2 + 1 = 3 < 11
    local breath = action_offer("m", "fire_breath")
    local ok, events = rules.apply("m", breath)
    t.ok(ok)
    t.eq(H.named(events, "damage")[1].total, 7)
    t.eq(H.view("hero").health.hp, 500 - 7)
    recharge_six("m", breath)
end)

H.test("Cockatrice: Petrifying Bite, a failed Con save (DC 11) Restrains the hero, not Petrifies", function()
    MK.fight("cockatrice", { hero_ac = 5 })
    H.rig({ { 15 }, { 2 }, { 5 } })                -- hit; 1d4+1; Con: 5 + 4 = 9 < 11
    t.ok(rules.apply("m", { kind = "attack", attack = "petrifying_bite", target = "hero" }))
    t.ok(H.view("hero").conditions.restrained ~= nil)
    t.ok(H.view("hero").conditions.petrified == nil)
end)

H.test("Cockatrice: Petrifying Bite, a successful Con save (DC 11) applies no condition", function()
    MK.fight("cockatrice", { hero_ac = 5 })
    H.rig({ { 15 }, { 2 }, { 10 } })               -- hit; 1d4+1; Con: 10 + 4 = 14 >= 11
    t.ok(rules.apply("m", { kind = "attack", attack = "petrifying_bite", target = "hero" }))
    t.ok(H.view("hero").conditions.restrained == nil)
end)

H.test("Cockatrice: a Restrained hero whose repeat Con save succeeds is free at its turn end", function()
    MK.fight("cockatrice", { hero_ac = 5 })
    H.rig({ { 15 }, { 2 }, { 5 } })                -- hit; 1d4+1; Con: 5 < 11 (Restrained)
    t.ok(rules.apply("m", { kind = "attack", attack = "petrifying_bite", target = "hero" }))
    H.activate("hero")
    H.constant(20)                                 -- the repeat save: 20 + 4 >= 11
    require("rules.turn").finish(H.ctx(), "hero")
    t.eq(H.view("hero").conditions.restrained, nil)
    t.eq(H.view("hero").conditions.petrified, nil)
end)

H.test("Cockatrice: a second failed repeat save Petrifies for 24 hours instead of Restrained", function()
    MK.fight("cockatrice", { hero_ac = 5 })
    H.rig({ { 15 }, { 2 }, { 5 } })
    t.ok(rules.apply("m", { kind = "attack", attack = "petrifying_bite", target = "hero" }))
    H.activate("hero")
    H.constant(1)                                  -- the repeat save: 1 + 4 < 11
    require("rules.turn").finish(H.ctx(), "hero")
    t.eq(H.view("hero").conditions.restrained, nil)
    local petrified = H.view("hero").conditions.petrified
    t.ok(petrified ~= nil)
    t.eq(petrified.instances[1].ends.turn, H.view("m").res.turn_count + 14400, "24 hours of rounds")
end)

H.test("Satyr: Hooves on a hit pushes a Medium hero 10 ft straight away, and the hit deals 1d4+3", function()
    MK.fight("satyr", { hero_ac = 5 })
    H.rig({ { 15 }, { 3 } })                       -- hit; 1d4+3 = 6
    t.ok(rules.apply("m", { kind = "attack", attack = "hooves", target = "hero" }))
    t.eq(H.view("hero").pos.col, 2)
    t.eq(H.view("hero").pos.row, 5)
    t.eq(H.view("hero").health.hp, 500 - 6)
end)

H.test("Satyr: Hooves that miss push nothing", function()
    MK.fight("satyr")
    H.constant(3)                                  -- 3 + 5 = 8 misses the hero's AC
    t.ok(rules.apply("m", { kind = "attack", attack = "hooves", target = "hero" }))
    t.eq(H.view("hero").pos.col, 4)
end)

H.test("Darkmantle: Crush with Advantage attaches and Blinds the hero; the hero's detach action frees it", function()
    MK.fight("darkmantle", { hero_ac = 5 })
    H.give("hero", "prone")                        -- a melee attack within 5 ft of a Prone target has Advantage
    H.rig({ { 3, 17 }, { 4 } })                    -- Advantage (kept 17 hits); 1d6+3 = 7
    t.ok(rules.apply("m", { kind = "attack", attack = "crush", target = "hero" }))
    t.ok(H.view("m").conditions.attached ~= nil)
    t.ok(H.view("hero").conditions.blinded ~= nil)
    H.activate("hero")
    t.ok(rules.apply("hero", { kind = "detach", target = "m" }))
    t.eq(H.view("m").conditions.attached, nil)
    t.eq(H.view("hero").conditions.blinded, nil)
end)

H.test("Worg: its Bite gives the next attack against the hero Advantage, used up by that roll", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "worg", col = 5, row = 5 }, { id = "pal", kind = "gnoll_warrior", col = 4, row = 6 } } })
    local view = H.view("hero")
    view.stats.ac = 5
    state.put(view, "stats")
    H.activate("m")
    H.rig({ { 15 }, { 4 } })                       -- hit; 1d8+3 = 7
    t.ok(rules.apply("m", { kind = "attack", attack = "bite", target = "hero" }))
    t.ok(H.view("hero").conditions.grant_advantage ~= nil)
    H.activate("pal")
    H.rig({ { 3, 17 }, { 4 } })                    -- Advantage (kept 17); Rend 1d6+2
    local _, events = rules.apply("pal", { kind = "attack", attack = "rend", target = "hero" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "advantage")
    t.eq(H.view("hero").conditions.grant_advantage, nil, "the one attack used it up")
end)

H.test("Worg: the Advantage ends at the start of the worg's next turn", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "worg", col = 5, row = 5 } } })
    H.activate("m")
    H.rig({ { 15 }, { 4 } })
    t.ok(rules.apply("m", { kind = "attack", attack = "bite", target = "hero" }))
    t.ok(H.view("hero").conditions.grant_advantage ~= nil)
    H.activate("m")
    t.eq(H.view("hero").conditions.grant_advantage, nil)
end)

H.test("Swarm of Insects: Bites deal 2d4+1 Poison, or 1d4+1 Poison while the swarm is Bloodied", function()
    MK.fight("swarm_of_insects", { hero_ac = 5 })
    local hero = H.view("hero")
    hero.stats.defenses = {}                       -- the fixture hero resists Poison: not under test here
    state.put(hero, "stats")
    H.rig({ { 15 }, { 3, 4 } })                    -- hit; 2d4 = 7, +1 = 8
    t.ok(rules.apply("m", { kind = "attack", attack = "bites", target = "hero" }))
    t.eq(H.view("hero").health.hp, 500 - 8)
    MK.fight("swarm_of_insects", { hero_ac = 5 })
    local fresh = H.view("hero")
    fresh.stats.defenses = {}
    state.put(fresh, "stats")
    H.patch("m", "health", { hp = 9 })             -- Bloodied: 9 of 19 Hit Points
    H.rig({ { 15 }, { 2 } })                       -- hit; 1d4 = 2, +1 = 3
    t.ok(rules.apply("m", { kind = "attack", attack = "bites", target = "hero" }))
    t.eq(H.view("hero").health.hp, 500 - 3)
end)

H.test("Crocodile: the grapple's escape DC is 12", function()
    MK.fight("crocodile", { hero_ac = 5 })
    H.rig({ { 15 }, { 5 } })                       -- hits; 1d8 + 2
    t.ok(rules.apply("m", { kind = "attack", attack = "bite", target = "hero" }))
    t.eq(H.view("hero").conditions.grappled.instances[1].dc, 12)
end)

H.test("Giant Goat: Ram on a charge (20 ft straight) adds 2d4 Bludgeoning and Prones the hero", function()
    charge_fight("giant_goat", 1, 5)
    H.rig({ { 15 }, { 4 }, { 3, 3 } })             -- hit; 1d6+3 = 7; 2d4 = 6
    t.ok(rules.apply("m", { kind = "attack", attack = "ram", target = "hero" }))
    t.eq(H.view("hero").health.hp, 500 - 13)
    t.ok(H.view("hero").conditions.prone ~= nil)
end)

H.test("Giant Goat: no charge without 20 ft of straight movement, so no extra damage and no Prone", function()
    charge_fight("giant_goat", 3, 5)               -- closes 10 ft only
    H.rig({ { 15 }, { 4 } })
    t.ok(rules.apply("m", { kind = "attack", attack = "ram", target = "hero" }))
    t.eq(H.view("hero").health.hp, 500 - 7)
    t.ok(H.view("hero").conditions.prone == nil)
end)

H.test("Giant Seahorse: Ram on a charge deals 2d8+2 Bludgeoning instead of 2d6+2", function()
    charge_fight("giant_seahorse", 1, 5)
    H.rig({ { 15 }, { 5, 6 } })                    -- hit; 2d8 = 11, +2 = 13
    t.ok(rules.apply("m", { kind = "attack", attack = "ram", target = "hero" }))
    t.eq(H.view("hero").health.hp, 500 - 13)
end)

H.test("Warhorse: Hooves on a charge add 2d4 Bludgeoning and Prone the hero", function()
    charge_fight("warhorse", 1, 5)
    H.rig({ { 15 }, { 3, 3 }, { 2, 2 } })          -- hit; 2d4+4 = 10; 2d4 = 4
    t.ok(rules.apply("m", { kind = "attack", attack = "hooves", target = "hero" }))
    t.eq(H.view("hero").health.hp, 500 - 14)
    t.ok(H.view("hero").conditions.prone ~= nil)
end)

H.test("Warhorse Skeleton: Hooves on a charge Prone a Large or smaller hero", function()
    charge_fight("warhorse_skeleton", 1, 5)
    H.rig({ { 15 }, { 4 } })                       -- hit; 1d6+4 = 8
    t.ok(rules.apply("m", { kind = "attack", attack = "hooves", target = "hero" }))
    t.ok(H.view("hero").conditions.prone ~= nil)
end)

---------------------------------------------------------------- actions, traits and riders the core lacks (PENDING)

pending("Darkmantle: Crush attaches on any hit (it covers only a Medium or smaller target, with Advantage): the "
    .. "attach rider runs only with Advantage, so a plain hit does not attach; suffocation is not modelled")
pending("Darkmantle: Darkness Aura (1/Day) is a 15-ft Emanation of magical darkness: no save, so monster "
    .. "actions do not run it")
pending("Gnoll Warrior: Rampage (1/Day): bonus_actions are data only (no offer in the core)")
pending("Gray Ooze: Corrosive Form destroys nonmagical ammunition that hits it: no ammunition hook")
pending("Gray Ooze: Corrosive Form: each weapon that hits it takes a cumulative -1 penalty: no weapon penalty state")
pending("Gray Ooze: Pseudopod hit gives the target's armor a -1 AC penalty: armor_penalty rider not modelled")
pending("Gray Ooze: Amorphous lets it pass a 1-inch gap: no movement limit in the core yet")
pending("Magmin: Ignited Illumination (Bonus Action) lights or extinguishes its flames: light only, no fight effect")
pending("Rust Monster: Antennae (Dex save DC 11) gives a worn or carried metal object a -1 penalty: item_penalty "
    .. "rider not modelled")
pending("Rust Monster: Destroy Metal destroys a 1-ft Cube of a nonmagical metal object: not offered by the core")
pending("Rust Monster: Reflexive Antennae (Reaction) when an attack roll hits it: reactions are not copied to Stats")
pending("Rust Monster: Multiattack is one Bite and two Antennae: the core counts attacks, not one of each")
pending("Sahuagin Warrior: Aquatic Charge (Bonus Action) swims straight at a visible enemy: bonus_actions are data only")
pending("Shadow: Draining Swipe lowers the target's Strength by 1d4 (dies at 0): reduce_score rider not modelled")
pending("Shadow: Shadow Stealth (Bonus Action Hide) only in Dim Light or Darkness: bonus_actions are data only")
pending("Troll Limb: Troll Spawn (a limb not destroyed within 24 hours may become a Troll) happens outside a fight")
pending("Ape: Rock (Recharge 6): ranged 25/50 ft, 2d6+3 Bludgeoning: an attack-roll action is not offered (monster "
    .. "actions run save actions only)")
pending("Crocodile: a Restrained rider ends with the grapple: no grapple-linked end in the core")
pending("Giant Seahorse: Bubble Dash (Bonus Action) swims half its Swim Speed underwater: bonus_actions are data only")
pending("Swarm of Insects: the swarm can't regain Hit Points or gain Temporary Hit Points: no heal block in the core")
