-- Weapon Mastery (SRD 5.2.1 p. 90: Cleave, Graze, Nick, Push, Sap, Slow, Topple, Vex), Unarmed
-- Strike (p. 190) and Improvised Weapons (Rules Glossary). A hero is a sheet Fighter whose
-- `weapon_masteries` name the masteries it has: a sheet weapon carries its mastery only when listed.
-- Foes are Ogres (68 HP, so one hit does not end the mastery under test). Tests marked PENDING core
-- are not run: the core does not yet implement that rule (see
-- artifacts/tmp/battle-splat/requests-weapons-mastery.md).
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local attack = require("rules.attack")
local movement = require("rules.movement")
local stats = require("rules.stats")

local STR16 = { str = 16, dex = 12, con = 14, int = 10, wis = 10, cha = 10 }
local DEX16 = { str = 10, dex = 16, con = 14, int = 10, wis = 10, cha = 10 }

-- A test the core cannot pass yet: registered under a PENDING name and printed, with nothing asserted.
local function pending(name, _body)
    t.test("PENDING core: " .. name, function() print("PENDING core: " .. name) end)
end

-- A level 1 Fighter hero at (5, 5) with the given sheet attacks, masteries and monsters.
local function fighter(opts)
    K.start({
        class = "fighter", level = 1, col = 5, row = 5, abilities = opts.abilities or STR16,
        attacks = opts.attacks, weapon_masteries = opts.masteries or {}, monsters = opts.monsters or {},
    })
    H.activate("hero")
end

local function masteries(...)
    local out = {}
    for index, id in ipairs({ ... }) do out[index] = { id = id } end
    return out
end

local function foe(col, row, kind) return { id = "foe", kind = kind or "ogre", col = col, row = row } end

local function pal(col, row) return { id = "pal", kind = "bandit", col = col, row = row } end

local function hp(id) return H.view(id).health.hp end

-- One weapon attack outside the Attack action's economy: returns the result and the call's events.
local function swing(who, target, weapon, opts)
    local ctx = H.ctx()
    local entry = stats.attack(H.view(who).stats, weapon)
    local result = attack.weapon_attack(ctx, H.view(who), H.view(target), entry, opts or { mode = "melee" })
    return result, ctx.events
end

-- A monster's melee blow, for attacks made against the hero.
local BLOW = { id = "blow", name = "Blow", melee = true, reach = 5, to_hit = 3, ability = "str",
    damage = { { dice = { 1, 6 }, bonus = 1, type = "piercing" } } }

---------------------------------------------------------------- Cleave

H.test("Cleave: a hit lets the weapon strike a second creature in reach, costing no action (p. 90)", function()
    fighter({
        attacks = { K.attack("greataxe", "melee", 5, "1d12+3", "slashing", "str") },
        masteries = masteries("greataxe"),
        monsters = { foe(6, 5), pal(5, 6) },
    })
    H.rig({ { 15 }, { 8 }, { 15 }, { 5 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "foe" }))
    local action_left = H.view("hero").res.action
    local before = hp("pal")
    t.ok(rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "pal", cleave = true }))
    t.eq(before - hp("pal"), 5, "no ability modifier on the second hit (p. 90)")
    t.eq(H.view("hero").res.action, action_left, "the extra attack is not an action")
    t.eq(H.left(), 0)
end)

H.test("Cleave: a negative ability modifier still applies to the second hit (p. 90)", function()
    fighter({
        abilities = { str = 8, dex = 12, con = 14, int = 10, wis = 10, cha = 10 },
        attacks = { K.attack("greataxe", "melee", 1, "1d12-1", "slashing", "str") },
        masteries = masteries("greataxe"),
        monsters = { foe(6, 5), pal(5, 6) },
    })
    -- Heavy weapon below STR 13: Disadvantage on each attack roll (p. 89), so two dice, the lower kept.
    H.rig({ { 15, 20 }, { 8 }, { 15, 20 }, { 5 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "foe" }))
    local before = hp("pal")
    t.ok(rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "pal", cleave = true }))
    t.eq(before - hp("pal"), 4, "5 - 1: the negative modifier is kept")
    t.eq(H.left(), 0)
end)

H.test("Cleave: once per turn, and only after a hit (p. 90)", function()
    fighter({
        attacks = { K.attack("greataxe", "melee", 5, "1d12+3", "slashing", "str") },
        masteries = masteries("greataxe"),
        monsters = { foe(6, 5), pal(5, 6) },
    })
    H.rig({ { 15 }, { 8 }, { 15 }, { 5 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "foe" }))
    t.ok(rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "pal", cleave = true }))
    local ok, reason = rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "pal", cleave = true })
    t.eq(ok, false)
    t.eq(reason, "no_cleave")
end)

H.test("Cleave: a miss gives no second attack (p. 90)", function()
    fighter({
        attacks = { K.attack("greataxe", "melee", 5, "1d12+3", "slashing", "str") },
        masteries = masteries("greataxe"),
        monsters = { foe(6, 5), pal(5, 6) },
    })
    H.rig({ { 2 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "foe" }))
    local ok, reason = rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "pal", cleave = true })
    t.eq(ok, false)
    t.eq(reason, "no_cleave")
end)

H.test("Cleave: the second creature must be within 5 ft of the first (p. 90)", function()
    fighter({
        attacks = { K.attack("greataxe", "melee", 5, "1d12+3", "slashing", "str") },
        masteries = masteries("greataxe"),
        -- In reach of the hero (5 ft) but 10 ft from the first target.
        monsters = { foe(6, 5), pal(4, 6) },
    })
    H.rig({ { 15 }, { 8 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "foe" }))
    local ok, reason = rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "pal", cleave = true })
    t.eq(ok, false)
    t.eq(reason, "invalid_target")
end)

H.test("Cleave limit: without the mastery no second attack is offered (p. 90)", function()
    fighter({
        attacks = { K.attack("greataxe", "melee", 5, "1d12+3", "slashing", "str") },
        masteries = {},
        monsters = { foe(6, 5), pal(5, 6) },
    })
    H.rig({ { 15 }, { 8 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "foe" }))
    local ok, reason = rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "pal", cleave = true })
    t.eq(ok, false)
    t.eq(reason, "no_cleave")
end)

H.test("Cleave still works after the hit kills the first creature (p. 90)", function()
    -- Bandit (11 HP): a Greataxe hit of 8 + 3 kills it; the Ogre next to it can still be cleaved.
    fighter({
        attacks = { K.attack("greataxe", "melee", 5, "1d12+3", "slashing", "str") },
        masteries = masteries("greataxe"),
        monsters = { pal(6, 5), foe(6, 6) },
    })
    H.rig({ { 15 }, { 8 }, { 15 }, { 5 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "pal" }))
    t.ok(H.view("pal").health.hp <= 0, "the Bandit is down")
    local action_left = H.view("hero").res.action
    t.ok(rules.apply("hero", { kind = "attack", weapon = "greataxe", target = "foe", cleave = true }))
    t.eq(68 - hp("foe"), 5, "no ability modifier on the second hit (p. 90)")
    t.eq(H.view("hero").res.action, action_left, "the extra attack is not an action")
    t.eq(H.left(), 0)
end)

---------------------------------------------------------------- Graze

H.test("Graze: a miss deals the attack's ability modifier in the weapon's type (p. 90)", function()
    fighter({
        attacks = { K.attack("greatsword", "melee", 5, "2d6+3", "slashing", "str") },
        masteries = masteries("greatsword"),
        monsters = { foe(6, 5) },
    })
    H.rig({ { 2 } })
    local result = swing("hero", "foe", "greatsword")
    t.eq(result.hit, false)
    t.eq(result.damage.total, 3)
    t.eq(result.damage.parts[1].type, "slashing")
    t.eq(H.left(), 0)
end)

H.test("Graze: a zero or negative modifier deals no damage (p. 90)", function()
    fighter({
        abilities = { str = 8, dex = 12, con = 14, int = 10, wis = 10, cha = 10 },
        attacks = { K.attack("greatsword", "melee", 1, "2d6-1", "slashing", "str") },
        masteries = masteries("greatsword"),
        monsters = { foe(6, 5) },
    })
    -- Heavy below STR 13: Disadvantage (p. 89); the lower die is kept.
    H.rig({ { 2, 20 } })
    local before = hp("foe")
    local result, events = swing("hero", "foe", "greatsword")
    t.eq(result.hit, false)
    t.eq(result.damage, nil)
    t.eq(hp("foe"), before)
    t.eq(#H.named(events, "mastery"), 0)
end)

H.test("Graze limit: without the mastery a miss deals nothing (p. 90)", function()
    fighter({
        attacks = { K.attack("greatsword", "melee", 5, "2d6+3", "slashing", "str") },
        masteries = {},
        monsters = { foe(6, 5) },
    })
    H.rig({ { 2 } })
    local before = hp("foe")
    local result = swing("hero", "foe", "greatsword")
    t.eq(result.hit, false)
    t.eq(result.damage, nil)
    t.eq(hp("foe"), before)
end)

---------------------------------------------------------------- Nick

H.test("Nick: the Light extra attack is part of the Attack action, no Bonus Action, once per turn (p. 90)", function()
    fighter({
        abilities = DEX16,
        attacks = {
            K.attack("shortsword", "melee", 5, "1d6+3", "piercing", "dex"),
            K.attack("scimitar", "melee", 5, "1d6+3", "slashing", "dex"),
        },
        masteries = masteries("scimitar"),
        monsters = { foe(6, 5) },
    })
    H.rig({ { 15 }, { 4 }, { 15 }, { 3 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "shortsword", target = "foe" }))
    local bonus_before = H.view("hero").res.bonus_action
    t.ok(rules.apply("hero", { kind = "attack", weapon = "scimitar", target = "foe", light = true }))
    t.eq(H.view("hero").res.bonus_action, bonus_before, "Nick spends no Bonus Action")
    local ok, reason = rules.apply("hero", { kind = "attack", weapon = "scimitar", target = "foe", light = true })
    t.eq(ok, false)
    t.eq(reason, "no_light_attack", "one Light extra attack per turn")
end)

H.test("Nick limit: without Nick the Light extra attack uses the Bonus Action (p. 89)", function()
    fighter({
        abilities = DEX16,
        attacks = {
            K.attack("shortsword", "melee", 5, "1d6+3", "piercing", "dex"),
            K.attack("scimitar", "melee", 5, "1d6+3", "slashing", "dex"),
        },
        masteries = {},
        monsters = { foe(6, 5) },
    })
    H.rig({ { 15 }, { 4 }, { 15 }, { 3 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "shortsword", target = "foe" }))
    local bonus_before = H.view("hero").res.bonus_action
    t.ok(rules.apply("hero", { kind = "attack", weapon = "scimitar", target = "foe", light = true }))
    t.eq(H.view("hero").res.bonus_action, bonus_before - 1)
end)

---------------------------------------------------------------- Push

H.test("Push: a hit pushes a Medium target 10 ft straight away (p. 90)", function()
    fighter({
        attacks = { K.attack("warhammer", "melee", 5, "1d8+3", "bludgeoning", "str") },
        masteries = masteries("warhammer"),
        monsters = { foe(6, 5, "bandit") },
    })
    H.rig({ { 15 }, { 4 } })
    swing("hero", "foe", "warhammer", { mode = "melee", push = true })
    t.eq(H.view("foe").pos, { col = 8, row = 5 })
end)

H.test("Push: a Large target is pushed too (p. 90)", function()
    fighter({
        attacks = { K.attack("warhammer", "melee", 5, "1d8+3", "bludgeoning", "str") },
        masteries = masteries("warhammer"),
        monsters = { foe(6, 5) },
    })
    H.rig({ { 15 }, { 4 } })
    swing("hero", "foe", "warhammer", { mode = "melee", push = true })
    t.eq(H.view("foe").pos, { col = 8, row = 5 })
end)

H.test("Push: a Huge target is not pushed (p. 90)", function()
    fighter({
        attacks = { K.attack("warhammer", "melee", 5, "1d8+3", "bludgeoning", "str") },
        masteries = masteries("warhammer"),
        monsters = { foe(6, 5) },
    })
    H.patch("foe", "info", { size = "huge" })
    H.rig({ { 15 }, { 4 } })
    swing("hero", "foe", "warhammer", { mode = "melee", push = true })
    t.eq(H.view("foe").pos, { col = 6, row = 5 })
end)

H.test("Push limit: without the mastery nothing is pushed (p. 90)", function()
    fighter({
        attacks = { K.attack("warhammer", "melee", 5, "1d8+3", "bludgeoning", "str") },
        masteries = {},
        monsters = { foe(6, 5) },
    })
    H.rig({ { 15 }, { 4 } })
    swing("hero", "foe", "warhammer", { mode = "melee", push = true })
    t.eq(H.view("foe").pos, { col = 6, row = 5 })
end)

---------------------------------------------------------------- Sap

H.test("Sap: the target's next attack roll has Disadvantage, until your next turn starts (p. 90)", function()
    fighter({
        attacks = { K.attack("longsword", "melee", 5, "1d8+3", "slashing", "str") },
        masteries = masteries("longsword"),
        monsters = { foe(6, 5) },
    })
    H.rig({ { 15 }, { 4 } })
    swing("hero", "foe", "longsword")
    local sapped = H.view("foe").conditions.sapped
    t.ok(sapped ~= nil, "sapped")
    t.eq(sapped.ends, { at = "turn_start", of = "hero", turn = H.view("hero").res.turn_count + 1 })
    H.activate("foe")
    t.ok(H.view("foe").conditions.sapped ~= nil, "still sapped during the foe's turn")
    H.activate("hero")
    t.eq(H.view("foe").conditions.sapped, nil, "ends when your next turn starts")
end)

H.test("Sap: the target's next attack roll has Disadvantage, then the mark is used (p. 90)", function()
    fighter({
        attacks = { K.attack("longsword", "melee", 5, "1d8+3", "slashing", "str") },
        masteries = masteries("longsword"),
        monsters = { foe(6, 5) },
    })
    H.rig({ { 15 }, { 4 } })
    swing("hero", "foe", "longsword")
    H.rig({ { 3, 15 } })
    local first = attack.weapon_attack(H.ctx(), H.view("foe"), H.view("hero"), BLOW, { mode = "melee" })
    t.eq(first.roll_mode, "disadvantage")
    t.eq(first.disadvantage, { "sapped" })
    t.eq(H.view("foe").conditions.sapped, nil, "used by that roll")
    H.rig({ { 1 } })
    local second = attack.weapon_attack(H.ctx(), H.view("foe"), H.view("hero"), BLOW, { mode = "melee" })
    t.eq(second.roll_mode, "normal")
    t.eq(H.left(), 0)
end)

H.test("Sap limit: without the mastery no Disadvantage is set (p. 90)", function()
    fighter({
        attacks = { K.attack("longsword", "melee", 5, "1d8+3", "slashing", "str") },
        masteries = {},
        monsters = { foe(6, 5) },
    })
    H.rig({ { 15 }, { 4 } })
    swing("hero", "foe", "longsword")
    t.eq(H.view("foe").conditions.sapped, nil)
end)

---------------------------------------------------------------- Slow

H.test("Slow: a hit that deals damage cuts Speed by 10 ft until your next turn, not stacking (p. 90)", function()
    fighter({
        attacks = { K.attack("club", "melee", 5, "1d4+3", "bludgeoning", "str") },
        masteries = masteries("club"),
        monsters = { foe(6, 5) },
    })
    t.eq(movement.speed(H.view("foe")), 40, "an Ogre's Speed")
    H.rig({ { 15 }, { 2 }, { 15 }, { 3 } })
    swing("hero", "foe", "club")
    t.eq(movement.speed(H.view("foe")), 30)
    t.eq(H.view("foe").conditions.slowed.ends, { at = "turn_start", of = "hero", turn = H.view("hero").res.turn_count + 1 })
    swing("hero", "foe", "club")
    t.eq(movement.speed(H.view("foe")), 30, "a second Slow does not reduce it further")
    H.activate("hero")
    t.eq(movement.speed(H.view("foe")), 40)
end)

H.test("Slow: a hit that deals no damage does not slow (p. 90)", function()
    fighter({
        abilities = { str = 1, dex = 12, con = 14, int = 10, wis = 10, cha = 10 },
        attacks = { K.attack("club", "melee", 2, "1d4-5", "bludgeoning", "str") },
        masteries = masteries("club"),
        monsters = { foe(6, 5) },
    })
    H.rig({ { 15 }, { 1 } })
    local result = swing("hero", "foe", "club")
    t.eq(result.hit, true)
    t.eq(movement.speed(H.view("foe")), 40)
end)

H.test("Slow limit: without the mastery Speed is unchanged (p. 90)", function()
    fighter({
        attacks = { K.attack("club", "melee", 5, "1d4+3", "bludgeoning", "str") },
        masteries = {},
        monsters = { foe(6, 5) },
    })
    H.rig({ { 15 }, { 2 } })
    swing("hero", "foe", "club")
    t.eq(movement.speed(H.view("foe")), 40)
end)

---------------------------------------------------------------- Topple

H.test("Topple: a hit makes the target save, DC 8 + ability mod + PB, or fall Prone (p. 90)", function()
    fighter({
        attacks = { K.attack("quarterstaff", "melee", 5, "1d6+3", "bludgeoning", "str") },
        masteries = masteries("quarterstaff"),
        monsters = { foe(6, 5) },
    })
    H.rig({ { 15 }, { 4 }, { 2 } })
    local _, events = swing("hero", "foe", "quarterstaff")
    local save = H.named(events, "saving_throw")[1]
    t.eq(save.dc, 8 + 3 + 2)
    t.eq(save.ability, "con")
    t.ok(H.view("foe").conditions.prone ~= nil, "a failed save is Prone")
end)

H.test("Topple: a passed save keeps the target upright (p. 90)", function()
    fighter({
        attacks = { K.attack("quarterstaff", "melee", 5, "1d6+3", "bludgeoning", "str") },
        masteries = masteries("quarterstaff"),
        monsters = { foe(6, 5) },
    })
    H.rig({ { 15 }, { 4 }, { 20 } })
    swing("hero", "foe", "quarterstaff")
    t.eq(H.view("foe").conditions.prone, nil)
end)

H.test("Topple limit: without the mastery no save is made (p. 90)", function()
    fighter({
        attacks = { K.attack("quarterstaff", "melee", 5, "1d6+3", "bludgeoning", "str") },
        masteries = {},
        monsters = { foe(6, 5) },
    })
    H.rig({ { 15 }, { 4 } })
    local _, events = swing("hero", "foe", "quarterstaff")
    t.eq(#H.named(events, "saving_throw"), 0)
    t.eq(H.view("foe").conditions.prone, nil)
end)

---------------------------------------------------------------- Vex

H.test("Vex: a hit that deals damage gives Advantage on your next attack on that creature (p. 90)", function()
    fighter({
        abilities = DEX16,
        attacks = { K.attack("shortsword", "melee", 5, "1d6+3", "piercing", "dex") },
        masteries = masteries("shortsword"),
        monsters = { foe(6, 5), { id = "other", kind = "bandit", col = 5, row = 6 } },
    })
    H.rig({ { 15 }, { 4 } })
    swing("hero", "foe", "shortsword")
    local vexed = H.view("foe").conditions.vexed
    t.eq(vexed.source, "hero")
    t.eq(vexed.ends, { at = "turn_end", of = "hero", turn = H.view("hero").res.turn_count + 1 })
    local advantage = attack.reasons(H.ctx(), H.view("hero"), H.view("other"), { mode = "melee" })
    t.eq(advantage, {}, "Vex is for the creature that was hit")
    -- Advantage keeps the higher die (2): a miss, so this attack does not Vex again.
    H.rig({ { 1, 2 } })
    local result = swing("hero", "foe", "shortsword")
    t.eq(result.roll_mode, "advantage")
    t.eq(result.hit, false)
    t.eq(H.view("foe").conditions.vexed, nil, "used by that attack")
end)

H.test("Vex: a hit that deals no damage gives no Advantage (p. 90)", function()
    fighter({
        abilities = { str = 10, dex = 1, con = 14, int = 10, wis = 10, cha = 10 },
        attacks = { K.attack("shortsword", "melee", 2, "1d6-5", "piercing", "dex") },
        masteries = masteries("shortsword"),
        monsters = { foe(6, 5) },
    })
    H.rig({ { 15 }, { 1 } })
    local result = swing("hero", "foe", "shortsword")
    t.eq(result.hit, true)
    t.eq(H.view("foe").conditions.vexed, nil)
end)

H.test("Vex limit: without the mastery no Advantage is set (p. 90)", function()
    fighter({
        abilities = DEX16,
        attacks = { K.attack("shortsword", "melee", 5, "1d6+3", "piercing", "dex") },
        masteries = {},
        monsters = { foe(6, 5) },
    })
    H.rig({ { 15 }, { 4 } })
    swing("hero", "foe", "shortsword")
    t.eq(H.view("foe").conditions.vexed, nil)
end)

---------------------------------------------------------------- Unarmed Strike (p. 190)

H.test("Unarmed Strike damage: STR + PB to hit, 1 + STR Bludgeoning damage (p. 190)", function()
    fighter({ monsters = { foe(6, 5) } })
    H.rig({ { 15 } })
    local result = swing("hero", "foe", "unarmed_strike")
    t.eq(result.hit, true)
    t.eq(result.bonus, 3 + 2, "Strength modifier plus Proficiency Bonus")
    t.eq(result.damage.total, 1 + 3)
    t.eq(result.damage.parts[1].type, "bludgeoning")
end)

H.test("Unarmed Strike Grapple: a STR or DEX save at 8 + STR + PB, else Grappled (p. 190)", function()
    fighter({ monsters = { foe(6, 5) } })
    H.rig({ { 1 } })
    local ok, events = rules.apply("hero", { kind = "grapple", target = "foe" })
    t.ok(ok)
    local save = H.named(events, "saving_throw")[1]
    t.eq(save.dc, 8 + 3 + 2)
    t.ok(save.ability == "str" or save.ability == "dex", "the target picks Strength or Dexterity")
    local grappled = H.view("foe").conditions.grappled
    t.ok(grappled ~= nil, "Grappled")
    t.eq(grappled.instances[1].dc, 8 + 3 + 2, "the escape DC is the grapple DC")
    t.eq(movement.speed(H.view("foe")), 0)
end)

H.test("Unarmed Strike Grapple: a successful save grapples nothing (p. 190)", function()
    fighter({ monsters = { foe(6, 5) } })
    H.rig({ { 20 } })
    t.ok(rules.apply("hero", { kind = "grapple", target = "foe" }))
    t.eq(H.view("foe").conditions.grappled, nil)
end)

H.test("Unarmed Strike Grapple: the target may be no more than one size larger (p. 190)", function()
    fighter({ monsters = { foe(6, 5) } })
    H.patch("foe", "info", { size = "huge" })
    local ok, reason = rules.apply("hero", { kind = "grapple", target = "foe" })
    t.eq(ok, false)
    t.eq(reason, "target_too_large")
    fighter({ monsters = { foe(6, 5) } })
    H.rig({ { 1 } })
    t.ok(rules.apply("hero", { kind = "grapple", target = "foe" }), "an Ogre (Large) is one size larger: allowed")
end)

H.test("Unarmed Strike Shove: a failed save means Prone, or 5 ft away (p. 190)", function()
    fighter({ monsters = { foe(6, 5) } })
    H.rig({ { 1 } })
    t.ok(rules.apply("hero", { kind = "shove", target = "foe", shove = "prone" }))
    t.ok(H.view("foe").conditions.prone ~= nil, "Prone")
    H.activate("hero")
    H.rig({ { 1 } })
    t.ok(rules.apply("hero", { kind = "shove", target = "foe", shove = "push" }))
    t.eq(H.view("foe").pos, { col = 7, row = 5 }, "5 ft straight away")
end)

H.test("Unarmed Strike Shove: a passed save leaves the target where it is (p. 190)", function()
    fighter({ monsters = { foe(6, 5) } })
    H.rig({ { 20 } })
    t.ok(rules.apply("hero", { kind = "shove", target = "foe", shove = "push" }))
    t.eq(H.view("foe").pos, { col = 6, row = 5 })
    t.eq(H.view("foe").conditions.prone, nil)
end)

pending("Unarmed Strike Grapple needs a free hand (p. 190): the core has no hand model", function()
    -- A hero with both hands full (two-handed weapon, or no free hand) cannot Grapple.
end)

---------------------------------------------------------------- Improvised weapons (Rules Glossary)

H.test("a thrown weapon's ranges: 20 ft normal, 60 ft long, beyond 60 ft refused (improvised 20/60)", function()
    -- The attack machinery given the improvised weapon's range; the entry is built here because the
    -- core has no improvised-weapon builder yet (see the PENDING test below).
    local improvised = { id = "improvised", name = "Improvised weapon", melee = true, ranged = true, reach = 5,
        range = { 20, 60 }, thrown = true, to_hit = 3, ability = "str",
        damage = { { dice = { 1, 4 }, bonus = 0, type = "bludgeoning" } } }
    H.start({ heroes = { { id = "hero", col = 0, row = 0 } }, monsters = { foe(4, 0, "bandit") } })
    local _, disadvantage = attack.reasons(H.ctx(), H.view("hero"), H.view("foe"), { mode = "ranged", range = improvised.range })
    t.eq(disadvantage, {}, "20 ft is normal range")
    H.place("foe", 5, 0)
    _, disadvantage = attack.reasons(H.ctx(), H.view("hero"), H.view("foe"), { mode = "ranged", range = improvised.range })
    t.eq(disadvantage, { "long_range" }, "25 ft is long range")
    H.place("foe", 12, 0)
    t.ok(attack.check(H.ctx(), H.view("hero"), improvised, H.view("foe"), "ranged"), "60 ft is still in range")
    H.place("foe", 13, 0)
    local refused, reason = attack.check(H.ctx(), H.view("hero"), improvised, H.view("foe"), "ranged")
    t.eq(refused, false)
    t.eq(reason, "out_of_range")
end)

pending("an improvised weapon is built by the core: 1d4 damage, no Proficiency Bonus (Rules Glossary)", function()
    -- The hero's improvised attack: to-hit = STR modifier only, damage 1d4 of a type the GM chooses.
end)
