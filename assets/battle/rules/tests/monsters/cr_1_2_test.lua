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

---------------------------------------------------------------- actions, traits and riders the core lacks (PENDING)

pending("Cockatrice: Petrifying Bite: a failed CON save (DC 11) Restrains; it repeats at the end of the "
    .. "target's next turn; a second failure Petrifies for 24 hours")
pending("Cockatrice: Petrifying Bite: a successful save applies no condition")
pending("Darkmantle: Crush covers a Medium or smaller target with Advantage on the attack (Blinded, "
    .. "suffocating); no cover without Advantage")
pending("Darkmantle: Darkness Aura (1/Day) is a 15-ft Emanation of magical darkness while Concentration "
    .. "holds; a second use in the day is refused")
pending("Gnoll Warrior: Rampage (1/Day): after damage to a Bloodied creature, half Speed and one Rend; "
    .. "refused against a creature above half its HP")
pending("Gray Ooze: Corrosive Form destroys nonmagical ammunition that hits it")
pending("Gray Ooze: Corrosive Form: each weapon that hits it takes a cumulative -1 penalty, destroyed at -5")
pending("Gray Ooze: Pseudopod hit gives the target's armor a -1 AC penalty, destroyed at AC 10")
pending("Gray Ooze: Amorphous lets it pass a 1-inch gap (movement in a fight; no limit in the core yet)")
pending("Magmin: Ignited Illumination (Bonus Action) lights or extinguishes its flames (light only; no fight effect)")
pending("Dust Mephit: Blinding Breath (Recharge 6): a failed Dex save (DC 10) in a 15-ft Cone Blinds "
    .. "until the end of its next turn; refused until a 6 is rolled")
pending("Dust Mephit: Sleep (1/Day) casts Sleep at spell save DC 10")
pending("Ice Mephit: Frost Breath (Recharge 6): Con save DC 10, 15-ft Cone, 3d4 Cold, half on a success; "
    .. "refused until a 6 is rolled")
pending("Ice Mephit: Fog Cloud (1/Day) casts Fog Cloud without components")
pending("Magma Mephit: Fire Breath (Recharge 6): Dex save DC 11, 15-ft Cone, 2d6 Fire, half on a success; "
    .. "refused until a 6 is rolled")
pending("Rust Monster: Antennae (Dex save DC 11) gives a worn or carried metal object a -1 penalty (armor "
    .. "AC, weapon attacks), destroyed at AC 10 or -5")
pending("Rust Monster: Destroy Metal destroys a 1-ft Cube of a nonmagical metal object within 5 ft")
pending("Rust Monster: Reflexive Antennae (Reaction) when an attack roll hits it")
pending("Rust Monster: Multiattack is one Bite and two Antennae (the core allows three of any listed attack)")
pending("Sahuagin Warrior: Aquatic Charge (Bonus Action) swims up to its Swim Speed straight at a visible enemy")
pending("Satyr: Hooves push a Medium or smaller target up to 10 ft away on a hit")
pending("Shadow: Draining Swipe lowers the target's Strength by 1d4 (dies at 0); a slain Humanoid rises "
    .. "as a Shadow 1d4 hours later")
pending("Shadow: Shadow Stealth (Bonus Action Hide) only in Dim Light or Darkness")
pending("Warhorse Skeleton: Hooves on a charge (20 ft straight toward) knock a Large or smaller target Prone")
pending("Troll Limb: Troll Spawn (a limb not destroyed within 24 hours may become a Troll) happens outside a fight")
pending("Worg: Bite gives the next attack against the target Advantage until the start of the worg's next turn")
pending("Ape: Rock (Recharge 6): ranged 25/50 ft, 2d6+3 Bludgeoning; refused until a 6 is rolled")
pending("Crocodile: the grapple escape DC is 12 (Athletics or Acrobatics check); Restrained ends with the grapple")
pending("Giant Goat: Ram on a charge (20 ft straight) adds 2d4 Bludgeoning and Prones a Large or smaller target")
pending("Giant Seahorse: Ram on a charge deals 2d8+2 Bludgeoning instead of 2d6+2")
pending("Giant Seahorse: Bubble Dash (Bonus Action) swims half its Swim Speed underwater without Opportunity Attacks")
pending("Swarm of Insects: a Bloodied swarm's Bites deal 1d4+1 Poison instead of 2d4+1")
pending("Swarm of Insects: the swarm can't regain Hit Points or gain Temporary Hit Points")
pending("Warhorse: Hooves on a charge add 2d4 Bludgeoning and Prone a Large or smaller target")
