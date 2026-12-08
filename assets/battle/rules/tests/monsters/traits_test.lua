-- Monster traits shared across bands (rules/features/monsters.lua). Until stat blocks' traits
-- become Stats.features in the core (requests-F.md R1), each test gives the trait to a Bandit
-- (WIS +0, CON +1, DEX +1, 11 HP) by hand.
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")
local features = require("rules.features")
local state = require("rules.state")

local function grant(id, trait, params, uses)
    local view = H.view(id)
    view.stats.features[trait] = params or true
    state.put(view, "stats")
    if uses then
        view.res.uses = view.res.uses or {}
        view.res.uses[trait] = features.use_record(uses, "long")
        state.put(view, "res")
    end
end

H.test("Magic Resistance: Advantage on a save against a spell", function()
    K.start({ spells = { "sacred_flame" }, foes = { K.foe("foe", 6, 1) } })
    grant("foe", "magic_resistance")
    H.rig({ { 4, 4 }, { 3, 18 } })
    local _, events = K.cast("sacred_flame", { target = "foe" })
    local save = H.named(events, "saving_throw")[1]
    t.eq(save.mode, "advantage")
    t.ok(save.success)
    t.eq(H.view("foe").health.hp, 11)
end)

H.test("Magic Resistance: no Advantage on a save that is not against a spell", function()
    K.start({ spells = {}, foes = { K.foe("foe", 6, 1) } })
    grant("foe", "magic_resistance")
    H.rig({ { 5 } })
    local result = require("rules.saves").roll(H.ctx(), H.view("foe"), "con", 10, { reason = "poison" })
    t.eq(result.mode, "normal")
end)

H.test("Legendary Resistance: a failed save becomes a success while a use is left", function()
    K.start({ spells = { "sacred_flame" }, foes = { K.foe("foe", 6, 1) } })
    grant("foe", "legendary_resistance", { uses = 1 }, 1)
    H.rig({ { 4, 4 }, { 2 } })
    local _, events = K.cast("sacred_flame", { target = "foe" })
    t.ok(H.named(events, "saving_throw")[1].success)
    t.eq(#H.named(events, "legendary_resistance"), 1)
    t.eq(H.view("foe").health.hp, 11)
    t.eq(features.left(H.view("foe"), "legendary_resistance"), 0)
end)

H.test("Legendary Resistance: with no use left the failure stands", function()
    K.start({ spells = { "sacred_flame" }, foes = { K.foe("foe", 6, 1) } })
    grant("foe", "legendary_resistance", { uses = 1 }, 1)
    H.rig({ { 4, 4 }, { 2 } })
    K.cast("sacred_flame", { target = "foe" })
    K.next_turn()
    H.rig({ { 4, 4 }, { 2 } })
    local _, events = K.cast("sacred_flame", { target = "foe" })
    t.eq(H.named(events, "saving_throw")[1].success, false)
    t.eq(H.view("foe").health.hp, 3)
end)

H.test("Legendary Resistance: the starting uses come from the trait's X/Day", function()
    local spec = features.get("legendary_resistance").uses({}, { uses = 3, uses_in_lair = 4 })
    t.eq(spec, { max = 3, recharge = "long" })
end)

---------------------------------------------------------------- shared traits (rules/features/monsters.lua)
local MK = require("rules.tests.monsters.kit")
local rules = require("rules")

local function part(count, sides, bonus, damage_type)
    return { dice = { count, sides }, bonus = bonus, type = damage_type }
end

-- The hero's first melee attack entry.
local function melee_entry(view)
    for _, attack in ipairs(view.stats.attacks) do
        if attack.melee and not attack.save then return attack end
    end
end

-- The hero (at 4, 5) swings at the Bandit "m" (at 5, 5; AC set to `ac`) with a d20 of `d20`.
local function hero_swings(d20, ac)
    local view = H.view("m")
    view.stats.ac = ac
    state.put(view, "stats")
    H.activate("hero")
    local entry = melee_entry(H.view("hero"))
    MK.lows(d20)
    local _, events = rules.apply("hero", { kind = "attack", attack = entry.id, target = "m", mode = "melee" })
    return events, entry
end

local function hero_and_bandit(hero_at)
    H.start({ heroes = { { id = "hero", col = hero_at or 4, row = 5 } },
        monsters = { { id = "m", kind = "bandit", col = 5, row = 5 } } })
    H.patch("hero", "health", { hp = 100, max = 100 })
end

H.test("Parry: a melee hit that AC + 2 stops misses, and the Reaction is spent", function()
    hero_and_bandit()
    grant("m", "parry", { ac_bonus = 2 })
    local entry = melee_entry(H.view("hero"))
    local events = hero_swings(11 - entry.to_hit, 10)          -- total 11 hits AC 10, not AC 12
    t.eq(H.named(events, "attack_roll")[1].hit, false)
    t.eq(H.named(events, "parry")[1].ac, 12)
    t.eq(H.view("m").res.reaction, 0)
end)

H.test("Parry: no Reaction left, the hit lands; a hit that clears AC + 2 is not parried", function()
    hero_and_bandit()
    grant("m", "parry", { ac_bonus = 2 })
    H.patch("m", "res", { reaction = 0 })
    local entry = melee_entry(H.view("hero"))
    t.eq(H.named(hero_swings(11 - entry.to_hit, 10), "attack_roll")[1].hit, true)
    H.patch("m", "res", { reaction = 1 })
    t.eq(#H.named(hero_swings(12 - entry.to_hit, 10), "parry"), 0)
    t.eq(H.view("m").res.reaction, 1)
end)

H.test("Bloodied Fury: Advantage on its attack rolls while Bloodied", function()
    hero_and_bandit()
    grant("m", "bloodied_fury")
    H.patch("m", "health", { hp = 5 })                           -- 5 of 11
    H.activate("m")
    H.rig({ { 3, 17 }, { 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "scimitar", target = "hero" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "advantage")
end)

H.test("Bloodied Fury: no Advantage above half its Hit Points", function()
    hero_and_bandit()
    grant("m", "bloodied_fury")
    H.patch("m", "health", { hp = 6 })
    H.activate("m")
    H.rig({ { 3 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "scimitar", target = "hero" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Flyby: no Opportunity Attack when it leaves the hero's reach; without Flyby there is one", function()
    local reactions = require("rules.reactions")
    hero_and_bandit()
    t.eq(#reactions.opportunity_offers(H.ctx(), H.view("m"), { col = 7, row = 5 }), 1)
    grant("m", "flyby")
    t.eq(#reactions.opportunity_offers(H.ctx(), H.view("m"), { col = 7, row = 5 }), 0)
end)

local FIRE_AURA = { area = { shape = "emanation", size = 10, origin = "self" }, damage = { part(1, 10, 0, "fire") } }

H.test("Fire Aura: at the end of its turn each creature in the 10-ft Emanation takes 1d10 Fire", function()
    hero_and_bandit(3)                                           -- 10 ft away
    grant("m", "fire_aura", FIRE_AURA)
    H.activate("m")
    H.rig({ { 7 } })
    rules.apply("m", { kind = "end_turn" })
    t.eq(H.view("hero").health.hp, 100 - 7)
end)

H.test("Fire Aura: 15 ft away takes nothing; not_while_incapacitated stops it", function()
    hero_and_bandit(2)
    grant("m", "fire_aura", FIRE_AURA)
    H.activate("m")
    rules.apply("m", { kind = "end_turn" })
    t.eq(H.view("hero").health.hp, 100)
    hero_and_bandit(4)
    grant("m", "fire_aura", { area = FIRE_AURA.area, damage = FIRE_AURA.damage, not_while_incapacitated = true })
    H.give("m", "incapacitated")
    H.activate("m")
    rules.apply("m", { kind = "end_turn" })
    t.eq(H.view("hero").health.hp, 100)
end)

local DEATH_BURST = { ability = "dex", dc = 10, area = { shape = "emanation", size = 5, origin = "self" },
    damage = { part(2, 4, 0, "fire") }, half = true }

H.test("Death Burst: at 0 Hit Points it bursts: 2d4 Fire, half on a DEX save, within 5 ft only", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 }, { id = "far", col = 1, row = 5 } },
        monsters = { { id = "m", kind = "bandit", col = 5, row = 5 } } })
    H.patch("hero", "health", { hp = 100, max = 100 })
    grant("m", "death_burst", DEATH_BURST)
    local damage = require("rules.damage")
    local far_hp = H.view("far").health.hp
    H.rig({ { 3, 3 }, { 2 } })                                   -- the burst's 2d4, the hero's save (fails)
    damage.apply(H.ctx(), H.view("m"), { { type = "cold", total = 20, faces = { 20 }, sides = 20 } },
        { source = "hero" })
    t.eq(H.view("hero").health.hp, 100 - 6)
    t.eq(H.view("far").health.hp, far_hp)
end)

H.test("Death Burst: a successful save halves it; no burst while it keeps Hit Points", function()
    hero_and_bandit()
    grant("m", "death_burst", DEATH_BURST)
    local damage = require("rules.damage")
    damage.apply(H.ctx(), H.view("m"), { { type = "cold", total = 5, faces = { 5 }, sides = 6 } }, { source = "hero" })
    t.eq(H.view("hero").health.hp, 100)
    H.rig({ { 4, 3 }, { 19 } })
    damage.apply(H.ctx(), H.view("m"), { { type = "cold", total = 20, faces = { 20 }, sides = 20 } },
        { source = "hero" })
    t.eq(H.view("hero").health.hp, 100 - 3)
end)

H.test("Corrosive Form: a creature that hits it in melee takes 1d8 Acid after the attack", function()
    hero_and_bandit()
    grant("m", "corrosive_form", { damage = { part(1, 8, 0, "acid") } })
    H.patch("m", "health", { hp = 100, max = 100 })
    hero_swings(19, 5)
    t.eq(H.view("hero").health.hp, 100 - 1)
end)

H.test("Corrosive Form: a miss deals nothing back", function()
    hero_and_bandit()
    grant("m", "corrosive_form", { damage = { part(1, 8, 0, "acid") } })
    hero_swings(1, 30)
    t.eq(H.view("hero").health.hp, 100)
end)
