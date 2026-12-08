-- Challenge Rating 1/8 stat blocks (data/monsters/cr_1_8.lua; trait code rules/features/monsters/cr_1_8.lua).
local H = require("rules.tests.helper")
local MK = require("rules.tests.monsters.kit")
local rules = require("rules")
local movement = require("rules.movement")
local reactions = require("rules.reactions")
local state = require("rules.state")
local attack = require("rules.attack")
local stats = require("rules.stats")

-- Drops one trait from a view's features (to show that the trait, not the data, causes an effect).
local function without(id, trait)
    local view = H.view(id)
    view.stats.features[trait] = nil
    state.put(view, "stats")
end

H.test("cr_1_8 data: every stat block is complete and consistent (hp = hit dice average, saves, PB)", function()
    t.eq(MK.check_band("cr_1_8"), {})
end)

H.test("cr_1_8: 19 stat blocks", function()
    local count = 0
    for _ in pairs(require("data.monsters.cr_1_8")) do count = count + 1 end
    t.eq(count, 19)
end)

MK.attack_tests("cr_1_8")

-- Each stat block as printed in the source (kind, name, AC, HP, Speed, Initiative, Passive Perception).
local STAT_BLOCKS = {
    { "bandit", "Bandit", 12, 11, 30, 1, 10 },
    { "cultist", "Cultist", 12, 9, 30, 1, 10 },
    { "goblin_minion", "Goblin Minion", 12, 7, 30, 2, 9 },
    { "guard", "Guard", 16, 11, 30, 1, 12 },
    { "kobold", "Kobold Warrior", 14, 7, 30, 2, 8 },
    { "merfolk_skirmisher", "Merfolk Skirmisher", 11, 11, 10, 1, 12 },
    { "noble", "Noble", 15, 9, 30, 1, 12 },
    { "stirge", "Stirge", 13, 5, 10, 3, 9 },
    { "warrior_infantry", "Warrior Infantry", 13, 9, 30, 0, 10 },
    { "blood_hawk", "Blood Hawk", 12, 7, 10, 2, 16 },
    { "camel", "Camel", 10, 17, 50, -1, 10 },
    { "flying_snake", "Flying Snake", 14, 5, 30, 2, 11 },
    { "giant_crab", "Giant Crab", 15, 13, 30, 1, 9 },
    { "giant_rat", "Giant Rat", 13, 7, 30, 3, 12 },
    { "giant_weasel", "Giant Weasel", 13, 9, 40, 3, 13 },
    { "mastiff", "Mastiff", 12, 5, 40, 2, 15 },
    { "mule", "Mule", 10, 11, 40, 0, 10 },
    { "pony", "Pony", 10, 11, 40, 0, 10 },
    { "venomous_snake", "Venomous Snake", 12, 5, 30, 2, 10 },
}

for _, row in ipairs(STAT_BLOCKS) do
    local kind, name, ac, hp, speed, initiative, passive = table.unpack(row)
    H.test(name .. ": stat block (AC, HP, Speed, Initiative, Passive Perception, CR 1/8)", function()
        H.start({ heroes = { { id = "hero", col = 10, row = 10 } },
            monsters = { { id = "m", kind = kind, col = 2, row = 2 } } })
        local view = H.view("m")
        t.eq(view.stats.name, name)
        t.eq(view.stats.ac, ac)
        t.eq(view.health.max, hp)
        t.eq(view.stats.speed, speed)
        t.eq(view.stats.initiative, initiative)
        t.eq(view.stats.senses.passive_perception, passive)
        t.eq(view.stats.cr, "1/8")
    end)
end

-- Pack Tactics (core): Advantage with an ally within 5 ft of the target that is not Incapacitated.
local PACK = { { "kobold", "Kobold Warrior", "dagger" }, { "giant_rat", "Giant Rat", "bite" },
    { "warrior_infantry", "Warrior Infantry", "spear" }, { "blood_hawk", "Blood Hawk", "beak" } }

for _, row in ipairs(PACK) do
    local kind, name, attack = table.unpack(row)
    H.test(name .. ": Pack Tactics gives Advantage with an ally beside the target", function()
        H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
            { id = "m", kind = kind, col = 5, row = 5 }, { id = "pal", kind = kind, col = 4, row = 6 } } })
        H.activate("m")
        H.rig({ { 3, 17 }, { 4 } })
        local _, events = rules.apply("m", { kind = "attack", attack = attack, target = "hero", mode = "melee" })
        local roll = H.named(events, "attack_roll")[1]
        t.eq(roll.roll_mode, "advantage")
        t.eq(roll.kept, 17)
    end)

    H.test(name .. ": no Pack Tactics when the ally is Incapacitated", function()
        H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
            { id = "m", kind = kind, col = 5, row = 5 }, { id = "pal", kind = kind, col = 4, row = 6 } } })
        H.give("pal", "incapacitated")
        H.activate("m")
        H.rig({ { 3 } })
        local _, events = rules.apply("m", { kind = "attack", attack = attack, target = "hero", mode = "melee" })
        t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
    end)
end

-- Sunlight Sensitivity (Kobold Warrior): Disadvantage on attack rolls in sunlight only.
H.test("Kobold Warrior: Sunlight Sensitivity gives Disadvantage in sunlight", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "kobold", col = 5, row = 5 } }, lighting = "sunlight" })
    H.activate("m")
    H.rig({ { 3, 17 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "dagger", target = "hero", mode = "melee" })
    local roll = H.named(events, "attack_roll")[1]
    t.eq(roll.roll_mode, "disadvantage")
    t.eq(roll.kept, 3)
end)

H.test("Kobold Warrior: no Sunlight Disadvantage out of the sun", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "kobold", col = 5, row = 5 } } })
    H.activate("m")
    H.rig({ { 3 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "dagger", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

-- Nimble Escape (Goblin Minion): Disengage or Hide as a Bonus Action, once per turn.
H.test("Goblin Minion: Nimble Escape takes Disengage as a Bonus Action", function()
    H.start({ heroes = { { id = "hero", col = 5, row = 5 } },
        monsters = { { id = "goblin", kind = "goblin_minion", col = 6, row = 5 } } })
    H.activate("goblin")
    t.ok(rules.apply("goblin", { kind = "disengage", bonus_action = true }))
    local view = H.view("goblin")
    t.eq(view.res.bonus_action, 0)
    t.eq(view.res.action, 1)
end)

H.test("Goblin Minion: Nimble Escape allows no Dash and no second Bonus Action", function()
    H.start({ heroes = { { id = "hero", col = 5, row = 5 } },
        monsters = { { id = "goblin", kind = "goblin_minion", col = 6, row = 5 } } })
    H.activate("goblin")
    local _, reason = rules.apply("goblin", { kind = "dash", bonus_action = true })
    t.eq(reason, "no_bonus_dash")
    t.ok(rules.apply("goblin", { kind = "disengage", bonus_action = true }))
    local ok
    ok, reason = rules.apply("goblin", { kind = "hide", bonus_action = true })
    t.eq(ok, false)
end)

-- Parry (Noble, Reaction; the shared `parry` of rules/features/monsters.lua). Two heroes swing at the noble (AC 15): a
-- total of 15 hits AC 15 and misses AC 17 once Parry adds 2.
local function parry_fight()
    H.start({ heroes = { { id = "hero", col = 5, row = 5 }, { id = "hero2", col = 5, row = 6 } },
        monsters = { { id = "n", kind = "noble", col = 4, row = 5 } } })
end

-- The first weapon attack of `who` at the noble, rigged to total `total` (its Attack bonus included).
local function swing(who, total)
    local attack
    for _, entry in ipairs(H.view(who).stats.attacks) do
        if not attack and entry.melee and entry.id ~= "unarmed_strike" then attack = entry end
    end
    local faces = { { total - attack.to_hit } }
    for _, part in ipairs(attack.damage) do
        if part.requires == nil and part.dice[1] > 0 then
            local dice = {}
            for i = 1, part.dice[1] do dice[i] = part.dice[2] end
            faces[#faces + 1] = dice
        end
    end
    H.rig(faces)
    -- savage = false: a Half-Orc hero's Savage Attacks would roll one more damage die.
    return rules.apply(who, { kind = "attack", weapon = attack.id, target = "n", mode = "melee", savage = false })
end

H.test("Noble: Parry turns a hit of 15 into a miss (AC 15 + 2 = 17) and spends the Reaction", function()
    parry_fight()
    H.activate("hero")
    local ok, events = swing("hero", 15)
    t.ok(ok)
    t.eq(#H.named(events, "parry"), 1)
    t.eq(#H.named(events, "damage"), 0)
    t.eq(H.view("n").health.hp, 9)
    t.eq(H.view("n").res.reaction, 0)
end)

H.test("Noble: Parry does not change a hit that still reaches AC + 2", function()
    parry_fight()
    H.activate("hero")
    local _, events = swing("hero", 17)
    t.eq(#H.named(events, "parry"), 0)
    local dealt = H.named(events, "damage")
    t.eq(#dealt, 1)
    t.eq(H.view("n").health.hp, math.max(0, 9 - dealt[1].total))
    t.eq(H.view("n").res.reaction, 1)
end)

H.test("Noble: one Parry per round (its Reaction is spent)", function()
    parry_fight()
    H.activate("hero")
    swing("hero", 15)
    H.activate("hero2")
    local _, events = swing("hero2", 15)               -- no Reaction left: the 15 hits
    t.eq(#H.named(events, "parry"), 0)
    t.eq(#H.named(events, "damage"), 1)
end)

H.test("Noble: no Parry while Incapacitated", function()
    parry_fight()
    H.give("n", "incapacitated")
    H.activate("hero")
    local _, events = swing("hero", 15)
    t.eq(#H.named(events, "parry"), 0)
    t.eq(#H.named(events, "damage"), 1)
    t.eq(H.view("n").res.reaction, 1)
end)

-- Ocean Spear (Merfolk Skirmisher): the rider Slowed (Speed -10 ft) until the end of the target's next turn.
H.test("Merfolk Skirmisher: a hit with Ocean Spear slows the target by 10 ft until the end of its next turn", function()
    MK.fight("merfolk_skirmisher", { hero_ac = 5 })
    H.rig({ { 19 }, { 1 }, { 1 } })                    -- hits; 1d6 piercing and 1d4 cold, each at 1
    local before = movement.speed(H.view("hero"))
    local ok = rules.apply("m", { kind = "attack", attack = "ocean_spear", target = "hero", mode = "melee" })
    t.ok(ok)
    local hero = H.view("hero")
    t.eq(movement.speed(hero), before - 10)
    t.eq(hero.conditions.slowed.instances[1].ends.at, "turn_end")
    t.eq(hero.conditions.slowed.instances[1].ends.of, "hero")
end)

H.test("Merfolk Skirmisher: a miss with Ocean Spear slows nothing", function()
    MK.fight("merfolk_skirmisher", { hero_ac = 5 })
    H.rig({ { 1 } })
    rules.apply("m", { kind = "attack", attack = "ocean_spear", target = "hero", mode = "melee" })
    t.eq(H.view("hero").conditions.slowed, nil)
end)

-- Prone rider (Mastiff Bite): a hit knocks a Medium or smaller target Prone, a larger one not.
H.test("Mastiff: a Bite that hits a Medium target knocks it Prone", function()
    MK.fight("mastiff", { hero_ac = 5 })
    H.rig({ { 19 }, { 3 } })                           -- hits; 1d6+1 = 4
    rules.apply("m", { kind = "attack", attack = "bite", target = "hero", mode = "melee" })
    t.ok(H.view("hero").conditions.prone ~= nil)
end)

H.test("Mastiff: a Bite that hits a Large target does not knock it Prone", function()
    MK.fight("mastiff", { hero_ac = 5 })
    local hero = H.view("hero")
    hero.info.size = "large"
    state.put(hero, "info")
    H.rig({ { 19 }, { 3 } })
    rules.apply("m", { kind = "attack", attack = "bite", target = "hero", mode = "melee" })
    t.eq(H.view("hero").conditions.prone, nil)
end)

-- Claw (Giant Crab): a hit grapples a Medium or smaller target.
H.test("Giant Crab: a Claw hit grapples a Medium target with escape DC 11", function()
    MK.fight("giant_crab", { hero_ac = 5 })
    H.rig({ { 19 }, { 4 } })                           -- hits; 1d6+1 = 5 (face 4)
    rules.apply("m", { kind = "attack", attack = "claw", target = "hero", mode = "melee" })
    t.ok(H.view("hero").conditions.grappled ~= nil)
    t.eq(H.view("hero").conditions.grappled.instances[1].dc, 11)
end)

H.test("Giant Crab: a Claw hit does not grapple a Large target", function()
    MK.fight("giant_crab", { hero_ac = 5 })
    local hero = H.view("hero")
    hero.info.size = "large"
    state.put(hero, "info")
    H.rig({ { 19 }, { 4 } })
    rules.apply("m", { kind = "attack", attack = "claw", target = "hero", mode = "melee" })
    t.eq(H.view("hero").conditions.grappled, nil)
end)

H.test("Flying Snake: Flyby, no Opportunity Attack when it flies out of the hero's reach", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "flying_snake", col = 5, row = 5 } } })
    t.eq(#reactions.opportunity_offers(H.ctx(), H.view("m"), { col = 7, row = 5 }), 0)
end)

H.test("Flying Snake: without Flyby the hero gets an Opportunity Attack as it leaves", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "flying_snake", col = 5, row = 5 } } })
    without("m", "flyby")
    t.eq(#reactions.opportunity_offers(H.ctx(), H.view("m"), { col = 7, row = 5 }), 1)
end)

H.test("Flying Snake: Flyby does not stop an Opportunity Attack when the hero moves away from it", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } },
        monsters = { { id = "m", kind = "flying_snake", col = 5, row = 5 } } })
    t.eq(#reactions.opportunity_offers(H.ctx(), H.view("hero"), { col = 2, row = 5 }), 1)
end)

-- Stirge Proboscis (attach, SRD p. 329): a hit attaches, a miss does not.
H.test("Stirge: a Proboscis that misses attaches to nothing", function()
    MK.fight("stirge", { hero_ac = 30 })
    H.rig({ { 1 } })
    rules.apply("m", { kind = "attack", attack = "proboscis", target = "hero", mode = "melee" })
    t.eq(H.view("m").conditions.attached, nil)
end)

H.test("Stirge: a Proboscis hit attaches, and no Proboscis is made while attached", function()
    MK.fight("stirge", { hero_ac = 5 })
    H.rig({ { 19 }, { 4 } })                           -- hits; 1d6+3 = 7
    t.ok(rules.apply("m", { kind = "attack", attack = "proboscis", target = "hero", mode = "melee" }))
    t.eq(H.view("m").conditions.attached.instances[1].target, "hero")
    local _, reason = attack.check(H.ctx(), H.view("m"), stats.attack(H.view("m").stats, "proboscis"),
        H.view("hero"), "melee")
    t.eq(reason, "attached")
end)

H.test("Stirge: the target takes 2d4 Necrotic at the start of each of the Stirge's turns", function()
    MK.fight("stirge", { hero_ac = 5 })
    H.rig({ { 19 }, { 4 } })
    rules.apply("m", { kind = "attack", attack = "proboscis", target = "hero", mode = "melee" })
    local hp = H.view("hero").health.hp
    H.rig({ { 3, 4 } })                                -- 2d4 = 7
    local ctx = H.ctx()
    require("rules.turn").begin(ctx, "m")
    t.eq(H.view("hero").health.hp, hp - 7)
    t.eq(H.named(ctx.events, "damage")[1].cause, "attach_drain")
end)

H.test("Stirge: it detaches by spending 5 ft of its movement, and the drain stops", function()
    MK.fight("stirge", { hero_ac = 5 })
    H.rig({ { 19 }, { 4 } })
    rules.apply("m", { kind = "attack", attack = "proboscis", target = "hero", mode = "melee" })
    t.ok(rules.apply("m", { kind = "move", path = { { col = 5, row = 4 } } }))
    t.eq(H.view("m").conditions.attached, nil)
    local hp = H.view("hero").health.hp
    require("rules.turn").begin(H.ctx(), "m")
    t.eq(H.view("hero").health.hp, hp, "no drain once detached")
end)

-- Blood Hawk Beak: 1d8+2 instead of 1d4+2 while the target is Bloodied (at half its Hit Points or fewer).
H.test("Blood Hawk: the Beak does 1d4+2 to a target above half its Hit Points", function()
    MK.fight("blood_hawk", { hero_ac = 5 })
    H.patch("hero", "health", { hp = 30, max = 40 })
    H.rig({ { 19 }, { 4 } })                           -- hits; 1d4+2 = 6
    rules.apply("m", { kind = "attack", attack = "beak", target = "hero", mode = "melee" })
    t.eq(H.view("hero").health.hp, 24)
end)

H.test("Blood Hawk: the Beak does 1d8+2 to a Bloodied target", function()
    MK.fight("blood_hawk", { hero_ac = 5 })
    H.patch("hero", "health", { hp = 20, max = 40 })   -- Bloodied: 20 of 40
    H.rig({ { 19 }, { 8 } })                           -- hits; 1d8+2 = 10
    rules.apply("m", { kind = "attack", attack = "beak", target = "hero", mode = "melee" })
    t.eq(H.view("hero").health.hp, 10)
end)

-- Fly and swim speeds (Stats copies `fly` and `swim` from the stat block).
H.test("Stirge: flies at its Fly Speed of 40 ft, not its 10 ft walk", function()
    H.start({ heroes = { { id = "hero", col = 10, row = 10 } },
        monsters = { { id = "m", kind = "stirge", col = 2, row = 2 } } })
    t.eq(movement.speed(H.view("m")), 40)
    t.eq(movement.flying(H.view("m")), true)
end)

local MOVERS = { { "blood_hawk", "fly", 60 }, { "flying_snake", "fly", 60 }, { "flying_snake", "swim", 30 },
    { "merfolk_skirmisher", "swim", 40 }, { "giant_crab", "swim", 30 }, { "venomous_snake", "swim", 30 } }

for _, row in ipairs(MOVERS) do
    local kind, field, feet = table.unpack(row)
    H.test(kind .. ": " .. field .. " speed " .. feet .. " ft is in its Stats", function()
        H.start({ heroes = { { id = "hero", col = 10, row = 10 } },
            monsters = { { id = "m", kind = kind, col = 2, row = 2 } } })
        t.eq(H.view("m").stats[field], feet)
    end)
end
