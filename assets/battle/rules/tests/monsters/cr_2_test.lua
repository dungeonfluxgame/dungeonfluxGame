-- Challenge Rating 2 stat blocks (data/monsters/cr_2.lua; trait code rules/features/monsters/cr_2.lua).
-- PENDING tests name a core capability that does not exist yet (artifacts/tmp/battle-splat/requests-cr_2.md);
-- they print PENDING and pass until the capability lands.
local H = require("rules.tests.helper")
local MK = require("rules.tests.monsters.kit")
local rules = require("rules")
local state = require("rules.state")
local conditions = require("rules.conditions")
local damage = require("rules.damage")
local saves = require("rules.saves")
local features = require("rules.features")

local BAND = require("data.monsters.cr_2")

local function pending(what)
    print("PENDING " .. what)
end

-- page, AC, HP, Initiative, walking Speed (SRD 5.2.1). Every stat block is CR 2, 450 XP.
local STATS = {
    allosaurus = { 344, 13, 51, 1, 60 },
    ankheg = { 259, 14, 45, 0, 30 },
    animated_rug_of_smothering = { 259, 12, 27, 4, 10 },
    awakened_tree = { 260, 13, 59, -2, 20 },
    azer_sentinel = { 261, 17, 39, 1, 30 },
    bandit_captain = { 261, 15, 52, 3, 30 },
    berserker = { 263, 13, 67, 1, 30 },
    black_dragon_wyrmling = { 263, 17, 33, 4, 30 },
    bronze_dragon_wyrmling = { 269, 15, 39, 2, 30 },
    centaur_trooper = { 272, 16, 45, 2, 50 },
    cultist_fanatic = { 278, 13, 44, 2, 30 },
    druid = { 282, 13, 44, 1, 30 },
    ettercap = { 284, 13, 44, 2, 30 },
    gargoyle = { 286, 15, 67, 2, 30 },
    gelatinous_cube = { 286, 6, 63, -4, 15 },
    ghast = { 287, 13, 36, 3, 30 },
    gibbering_mouther = { 288, 9, 52, -1, 20 },
    giant_boar = { 349, 13, 42, 0, 40 },
    giant_constrictor_snake = { 350, 12, 60, 2, 30 },
    giant_elk = { 351, 14, 42, 6, 60 },
    green_dragon_wyrmling = { 293, 17, 38, 3, 30 },
    griffon = { 295, 12, 59, 2, 30 },
    grick = { 295, 14, 54, 2, 30 },
    hunter_shark = { 356, 12, 45, 2, 5 },
    merrow = { 308, 13, 45, 2, 10 },
    mimic = { 308, 12, 58, 3, 20 },
    minotaur_skeleton = { 326, 12, 45, 0, 40 },
    ochre_jelly = { 312, 8, 52, -2, 20 },
    ogre = { 312, 11, 68, -1, 40 },
    ogre_zombie = { 344, 8, 85, -2, 30 },
    pegasus = { 313, 12, 59, 2, 60 },
    plesiosaurus = { 358, 13, 68, 2, 20 },
    polar_bear = { 359, 12, 42, 2, 40 },
    priest = { 316, 13, 38, 0, 30 },
    rhinoceros = { 360, 13, 45, -1, 40 },
    saber_toothed_tiger = { 360, 13, 52, 3, 40 },
    sea_hag = { 322, 14, 52, 1, 30 },
    silver_dragon_wyrmling = { 324, 17, 45, 2, 30 },
    swarm_of_venomous_snakes = { 362, 14, 36, 4, 30 },
    white_dragon_wyrmling = { 339, 16, 32, 2, 30 },
    will_o_wisp = { 341, 19, 27, 9, 5 },
    wererat = { 338, 13, 60, 3, 30 },
}

H.test("cr_2 data: every stat block is complete and consistent (hp = hit dice average, saves, PB)", function()
    t.eq(MK.check_band("cr_2"), {})
end)

H.test("cr_2: 42 stat blocks", function()
    local count = 0
    for _ in pairs(BAND) do count = count + 1 end
    t.eq(count, 42)
end)

local ids = {}
for id in pairs(STATS) do ids[#ids + 1] = id end
table.sort(ids)
for _, id in ipairs(ids) do
    local want = STATS[id]
    H.test(id .. ": stat block (page, AC, HP, Initiative, Speed, CR 2, 450 XP)", function()
        local m = BAND[id]
        t.eq({ page = m.page, ac = m.ac, hp = m.hp, initiative = m.initiative, speed = m.speed, cr = m.cr, xp = m.xp },
            { page = want[1], ac = want[2], hp = want[3], initiative = want[4], speed = want[5], cr = "2", xp = 450 })
    end)
end

MK.attack_tests("cr_2")

-- Traits and riders the core runs today -------------------------------------------------------

H.test("Berserker: Bloodied Frenzy gives Advantage on attack rolls while Bloodied (33 of 67)", function()
    MK.fight("berserker", { hero_ac = 5 })
    H.feature("m", "bloodied_frenzy")
    H.patch("m", "health", { hp = 33 })
    H.rig({ { 3, 17 }, { 4 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "greataxe", target = "hero", mode = "melee" })
    local roll = H.named(events, "attack_roll")[1]
    t.eq(roll.roll_mode, "advantage")
    t.eq(roll.kept, 17)
    t.eq(H.view("hero").health.hp, 500 - 7)
end)

H.test("Berserker: no Bloodied Frenzy at full Hit Points (67 of 67)", function()
    MK.fight("berserker", { hero_ac = 5 })
    H.feature("m", "bloodied_frenzy")
    H.rig({ { 3 }, { 4 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "greataxe", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Berserker: Bloodied Frenzy gives Advantage on a saving throw while Bloodied", function()
    MK.fight("berserker", { hero_ac = 5 })
    H.feature("m", "bloodied_frenzy")
    H.patch("m", "health", { hp = 33 })
    H.rig({ { 3, 17 } })
    t.eq(saves.roll(H.ctx(), H.view("m"), "wis", 10, { reason = "test" }).mode, "advantage")
end)

H.test("Berserker: no Bloodied Frenzy on a saving throw at full Hit Points", function()
    MK.fight("berserker", { hero_ac = 5 })
    H.feature("m", "bloodied_frenzy")
    H.rig({ { 3 } })
    t.eq(saves.roll(H.ctx(), H.view("m"), "wis", 10, { reason = "test" }).mode, "normal")
end)

H.test("Giant Boar: Bloodied Fury (cr_1_4) gives Advantage on melee attack rolls while Bloodied (21 of 42)", function()
    MK.fight("giant_boar", { hero_ac = 5 })
    H.feature("m", "bloodied_fury")
    H.patch("m", "health", { hp = 21 })
    H.rig({ { 3, 17 }, { 2, 3 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "gore", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "advantage")
    t.eq(H.view("hero").health.hp, 500 - 8)
end)

H.test("Giant Boar: no Bloodied Fury at full Hit Points", function()
    MK.fight("giant_boar", { hero_ac = 5 })
    H.feature("m", "bloodied_fury")
    H.rig({ { 3 }, { 2, 3 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "gore", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

local function fire_aura_fight()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 }, { id = "far", col = 10, row = 5 } },
        monsters = { { id = "m", kind = "azer_sentinel", col = 5, row = 5 } } })
    H.feature("m", "fire_aura", BAND.azer_sentinel.traits.fire_aura)
    H.activate("m")
end

H.test("Azer Sentinel: Fire Aura deals 1d10 Fire to the hostile creature within 5 ft at the end of its turn", function()
    fire_aura_fight()
    H.rig({ { 7 } })
    t.ok((rules.apply("m", { kind = "end_turn" })))
    t.eq(H.view("hero").health.hp, H.view("hero").health.max - 7)
end)

H.test("Azer Sentinel: Fire Aura does not reach a hostile creature 25 ft away", function()
    fire_aura_fight()
    H.rig({ { 7 } })
    rules.apply("m", { kind = "end_turn" })
    t.eq(H.view("far").health.hp, H.view("far").health.max)
end)

H.test("Hunter Shark: Wounded Prey gives Advantage on its Bite against a target below full Hit Points", function()
    MK.fight("hunter_shark", { hero_ac = 5 })
    H.feature("m", "wounded_prey", BAND.hunter_shark.traits.wounded_prey)
    H.patch("hero", "health", { hp = 400, max = 500 })
    H.rig({ { 3, 17 }, { 1, 1, 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "bite", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "advantage")
    t.eq(H.view("hero").health.hp, 400 - 7)
end)

H.test("Hunter Shark: no Wounded Prey Advantage against a target at full Hit Points", function()
    MK.fight("hunter_shark", { hero_ac = 5 })
    H.feature("m", "wounded_prey", BAND.hunter_shark.traits.wounded_prey)
    H.rig({ { 3 }, { 1, 1, 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "bite", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Ankheg: Grappler's Advantage on its Bite against a creature it is Grappling", function()
    MK.fight("ankheg", { hero_ac = 5 })
    H.feature("m", "grapple_advantage", BAND.ankheg.traits.grapple_advantage)
    conditions.add(H.ctx(), H.view("hero"), "grappled", { source = "m" })
    H.rig({ { 3, 17 }, { 1, 1 }, { 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "bite", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "advantage")
end)

H.test("Ankheg: no Grappler's Advantage against a creature it is not Grappling", function()
    MK.fight("ankheg", { hero_ac = 5 })
    H.feature("m", "grapple_advantage", BAND.ankheg.traits.grapple_advantage)
    H.rig({ { 3 }, { 1, 1 }, { 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "bite", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Mimic: Grappler's Advantage on its Bite against a creature it is Grappling", function()
    MK.fight("mimic", { hero_ac = 5 })
    H.feature("m", "grapple_advantage", BAND.mimic.traits.grapple_advantage)
    conditions.add(H.ctx(), H.view("hero"), "grappled", { source = "m" })
    H.rig({ { 3, 17 }, { 1 }, { 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "bite", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "advantage")
end)

H.test("Mimic: no Grappler's Advantage against a creature it is not Grappling", function()
    MK.fight("mimic", { hero_ac = 5 })
    H.feature("m", "grapple_advantage", BAND.mimic.traits.grapple_advantage)
    H.rig({ { 3 }, { 1 }, { 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "bite", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Ogre Zombie: Undead Fortitude keeps it at 1 Hit Point when its CON save beats 5 + the damage", function()
    MK.fight("ogre_zombie")
    H.patch("m", "health", { hp = 10 })
    H.rig({ { 20 } })                                   -- CON +4: 24 against DC 5 + 10 = 15
    damage.apply(H.ctx(), H.view("m"), { { type = "bludgeoning", total = 10, faces = { 10 }, sides = 10 } }, {})
    t.eq(H.view("m").health.hp, 1)
end)

H.test("Ogre Zombie: Radiant damage to 0 Hit Points is no Undead Fortitude (no save is rolled)", function()
    MK.fight("ogre_zombie")
    H.patch("m", "health", { hp = 10 })
    damage.apply(H.ctx(), H.view("m"), { { type = "radiant", total = 10, faces = { 10 }, sides = 10 } }, {})
    t.eq(H.view("m").health.hp, 0)
end)

H.test("Griffon: a Rend that hits a Medium creature grapples it", function()
    MK.fight("griffon")
    H.rig({ { 19 }, { 1 } })
    rules.apply("m", { kind = "attack", attack = "rend", target = "hero", mode = "melee" })
    t.ok(conditions.has(H.view("hero"), "grappled"))
end)

H.test("Griffon: a Rend that hits a Large creature does not grapple it (Medium or smaller only)", function()
    MK.fight("griffon")
    local view = H.view("hero")
    view.info.size = "large"
    state.put(view, "info")
    H.rig({ { 19 }, { 1 } })
    rules.apply("m", { kind = "attack", attack = "rend", target = "hero", mode = "melee" })
    t.eq(conditions.has(H.view("hero"), "grappled"), false)
end)

H.test("Griffon: Multiattack is two Rend attacks, not three", function()
    MK.fight("griffon")
    H.rig({ { 19 }, { 1 }, { 19 }, { 1 } })
    t.ok((rules.apply("m", { kind = "attack", attack = "rend", target = "hero", mode = "melee" })))
    t.ok((rules.apply("m", { kind = "attack", attack = "rend", target = "hero", mode = "melee" })))
    t.eq((rules.apply("m", { kind = "attack", attack = "rend", target = "hero", mode = "melee" })), false)
end)

H.test("Giant Constrictor Snake: a failed Strength save takes 2d8+4 and grapples a Large or smaller creature", function()
    MK.fight("giant_constrictor_snake")
    H.rig({ { 2 }, { 8, 8 } })
    local ok, events = rules.apply("m", { kind = "attack", attack = "constrict", target = "hero" })
    t.ok(ok, tostring(events))
    t.eq(H.view("hero").health.hp, 500 - 20)
    t.ok(conditions.has(H.view("hero"), "grappled"))
end)

H.test("Giant Constrictor Snake: a Strength save that succeeds takes no damage and grapples nothing", function()
    MK.fight("giant_constrictor_snake")
    H.rig({ { 20 } })
    local ok = rules.apply("m", { kind = "attack", attack = "constrict", target = "hero" })
    t.ok(ok)
    t.eq(H.view("hero").health.hp, 500)
    t.eq(conditions.has(H.view("hero"), "grappled"), false)
end)

H.test("Ettercap: a Bite that hits poisons the target", function()
    MK.fight("ettercap", { hero_ac = 15 })
    H.rig({ { 19 }, { 1 }, { 1 } })
    rules.apply("m", { kind = "attack", attack = "bite", target = "hero", mode = "melee" })
    t.ok(conditions.has(H.view("hero"), "poisoned"))
end)

H.test("Ettercap: a Bite that misses does not poison", function()
    MK.fight("ettercap", { hero_ac = 15 })
    H.rig({ { 5 } })                                    -- 5 + 4 = 9 is below AC 15
    rules.apply("m", { kind = "attack", attack = "bite", target = "hero", mode = "melee" })
    t.eq(conditions.has(H.view("hero"), "poisoned"), false)
end)

H.test("Saber-Toothed Tiger: Nimble Escape takes Disengage as its Bonus Action, once a turn", function()
    MK.fight("saber_toothed_tiger")
    t.ok((rules.apply("m", { kind = "disengage", bonus_action = true })))
    t.eq((rules.apply("m", { kind = "hide", bonus_action = true })), false)
end)

-- Bandit Captain's Parry is the cr_1_8 "parry" feature. A hero (on the other side) attacks the captain
-- with its first melee attack, the d20 rigged so that the attack's total is `total`.
local function parry_fight()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "bandit_captain", col = 5, row = 5 } } })
    H.feature("m", "parry", BAND.bandit_captain.traits.parry)
    H.activate("hero")
end

local function hero_attack(total)
    local hero = H.view("hero")
    hero.stats.features = {}                            -- the hero's own damage rerolls are not under test
    state.put(hero, "stats")
    local attack
    for _, entry in ipairs(hero.stats.attacks) do
        if entry.melee and not attack then attack = entry end
    end
    local rigged = { { total - attack.to_hit } }
    for _, part in ipairs(attack.damage) do
        local faces = {}
        for i = 1, part.dice[1] do faces[i] = 4 end     -- a 1 would be rerolled by the hero's style
        if #faces > 0 then rigged[#rigged + 1] = faces end
    end
    H.rig(rigged)
    local ok, events = rules.apply("hero", { kind = "attack", attack = attack.id, target = "m", mode = "melee" })
    return ok, events, attack
end

H.test("Bandit Captain: Parry turns a hit of 15 into a miss (AC 15 + 2 = 17) and spends the Reaction", function()
    parry_fight()
    local ok, events = hero_attack(15)                  -- hits AC 15, misses AC 17
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "parry"), 1)
    t.eq(#H.named(events, "damage"), 0)
    t.eq(H.view("m").res.reaction, 0)
end)

H.test("Bandit Captain: Parry does not change a hit that still reaches AC + 2", function()
    parry_fight()
    local ok, events, attack = hero_attack(17)          -- 17 = AC 15 + 2: still hits
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "parry"), 0)
    t.eq(H.view("m").res.reaction, 1)
    local dealt = 0
    for _, part in ipairs(attack.damage) do dealt = dealt + 4 * part.dice[1] + (part.bonus or 0) end
    t.eq(H.view("m").health.hp, 52 - dealt)
end)

local function squares(list)
    local out = {}
    for _, square in ipairs(list) do out[#out + 1] = { col = square[1], row = square[2] } end
    return out
end

local function has_entry(list, wanted)
    for _, entry in ipairs(list) do
        if entry == wanted then return true end
    end
    return false
end

-- Recharge breath weapons and areas (monster_actions.lua) ----------------------------------------

local function monster_action(id, aim)
    return { kind = "monster_action", action = id, toward = aim }
end

H.test("Ankheg: Acid Spray, a 30-ft Line, DEX DC 12, 4d6 Acid (half on a success), then Recharge 6", function()
    MK.fight("ankheg", { hero_at = { 8, 5 } })
    H.rig({ { 6, 6, 6, 6 }, { 1 } })                   -- the damage, then the save (1 + 1 = 2, fails)
    local ok, events = rules.apply("m", monster_action("acid_spray", { col = 7, row = 5 }))
    t.eq(ok, true, tostring(events))
    t.eq(H.named(events, "damage")[1].total, 24)
    t.eq(features.left(H.view("m"), "acid_spray"), 0)
    t.eq(select(2, rules.apply("m", monster_action("acid_spray", { col = 7, row = 5 }))), "recharging")
end)

H.test("Black Dragon Wyrmling: Acid Breath, a 15-ft Line, DEX DC 11, 5d8 Acid; Recharge 5-6 restores on a 5", function()
    MK.fight("black_dragon_wyrmling", { hero_at = { 7, 5 } })
    H.rig({ { 8, 8, 8, 8, 8 }, { 1 } })
    local ok, events = rules.apply("m", monster_action("acid_breath", { col = 6, row = 5 }))
    t.eq(ok, true, tostring(events))
    t.eq(H.named(events, "damage")[1].total, 40)
    t.eq(features.left(H.view("m"), "acid_breath"), 0)
    H.rig({ { 5 } })
    H.activate("m")
    t.eq(features.left(H.view("m"), "acid_breath"), 1)
    H.rig({ { 1, 1, 1, 1, 1 }, { 20 } })              -- a success: half of 5
    _, events = rules.apply("m", monster_action("acid_breath", { col = 6, row = 5 }))
    t.eq(H.named(events, "damage")[1].total, 2)
end)

H.test("Bronze Dragon Wyrmling: Lightning Breath, a 40-ft Line, DEX DC 12, 3d10 Lightning", function()
    MK.fight("bronze_dragon_wyrmling", { hero_at = { 7, 5 } })
    H.rig({ { 10, 10, 10 }, { 1 } })
    local ok, events = rules.apply("m", monster_action("lightning_breath", { col = 6, row = 5 }))
    t.eq(ok, true, tostring(events))
    t.eq(H.named(events, "damage")[1].total, 30)
end)

H.test("Green Dragon Wyrmling: Poison Breath, a 15-ft Cone, CON DC 11, 6d6 Poison", function()
    MK.fight("green_dragon_wyrmling", { hero_at = { 7, 5 } })
    H.rig({ { 6, 6, 6, 6, 6, 6 }, { 1 } })             -- 1 + 4 = 5, fails: half, as the hero resists Poison
    local ok, events = rules.apply("m", monster_action("poison_breath", { col = 6, row = 5 }))
    t.eq(ok, true, tostring(events))
    t.eq(H.named(events, "damage")[1].total, 18)
end)

H.test("Silver Dragon Wyrmling: Cold Breath, a 15-ft Cone, CON DC 13, 4d8 Cold", function()
    MK.fight("silver_dragon_wyrmling", { hero_at = { 7, 5 } })
    H.rig({ { 8, 8, 8, 8 }, { 1 } })                   -- 1 + 4 = 5, fails
    local ok, events = rules.apply("m", monster_action("cold_breath", { col = 6, row = 5 }))
    t.eq(ok, true, tostring(events))
    t.eq(H.named(events, "damage")[1].total, 32)
end)

H.test("White Dragon Wyrmling: Cold Breath, a 15-ft Cone, CON DC 12, 5d8 Cold", function()
    MK.fight("white_dragon_wyrmling", { hero_at = { 7, 5 } })
    H.rig({ { 8, 8, 8, 8, 8 }, { 1 } })
    local ok, events = rules.apply("m", monster_action("cold_breath", { col = 6, row = 5 }))
    t.eq(ok, true, tostring(events))
    t.eq(H.named(events, "damage")[1].total, 40)
end)

H.test("Gibbering Mouther: Blinding Spittle, a 10-ft Sphere within 30 ft, DEX DC 10, 2d6 Radiant and Blinded on a failure", function()
    MK.fight("gibbering_mouther", { hero_at = { 7, 5 } })
    H.rig({ { 6, 6 }, { 1 } })
    local ok, events = rules.apply("m", { kind = "monster_action", action = "blinding_spittle",
        point = { col = 7, row = 5 } })
    t.eq(ok, true, tostring(events))
    t.eq(H.named(events, "damage")[1].total, 12)
    t.ok(H.view("hero").conditions.blinded ~= nil, "Blinded until the end of the mouther's next turn")
    t.eq(features.left(H.view("m"), "blinding_spittle"), 0)
end)

-- Charge (monster_actions and attack.lua charged): a move of 20+ ft straight toward the target ----

local function charge_fight(kind, hero_col, route)
    H.start({ heroes = { { id = "hero", col = hero_col, row = 5 } }, monsters = {
        { id = "m", kind = kind, col = 5, row = 5 } } })
    H.patch("hero", "health", { hp = 500, max = 500 })
    local view = H.view("hero")
    view.stats.ac = 5
    state.put(view, "stats")
    H.activate("m")
    rules.apply("m", { kind = "move", path = squares(route) })
end

H.test("Giant Boar: Gore after a 20-ft charge adds 2d6 Piercing and Prones a Large or smaller target", function()
    charge_fight("giant_boar", 11, { { 6, 5 }, { 7, 5 }, { 8, 5 }, { 9, 5 } })
    H.rig({ { 10 }, { 3, 4 }, { 4, 4 } })              -- hit; 2d6+3 = 10; the extra 2d6 = 8
    local ok, events = rules.apply("m", { kind = "attack", attack = "gore", target = "hero", mode = "melee" })
    t.eq(ok, true, tostring(events))
    t.eq(#H.named(events, "charge"), 1)
    t.eq(H.named(events, "damage")[1].total, 18)
    t.ok(H.view("hero").conditions.prone ~= nil)
end)

H.test("Giant Boar: Gore after moving only 5 ft is no charge (the base damage alone)", function()
    charge_fight("giant_boar", 8, { { 6, 5 } })
    H.rig({ { 10 }, { 3, 4 } })
    local ok, events = rules.apply("m", { kind = "attack", attack = "gore", target = "hero", mode = "melee" })
    t.eq(ok, true, tostring(events))
    t.eq(#H.named(events, "charge"), 0)
    t.eq(H.named(events, "damage")[1].total, 10)
    t.eq(H.view("hero").conditions.prone, nil)
end)

H.test("Rhinoceros: Gore after a 20-ft charge adds 2d8 Piercing and Prones", function()
    charge_fight("rhinoceros", 11, { { 6, 5 }, { 7, 5 }, { 8, 5 }, { 9, 5 } })
    H.rig({ { 15 }, { 4, 4 }, { 3, 6 } })              -- 2d8+5 = 13, extra 2d8 = 9
    rules.apply("m", { kind = "attack", attack = "gore", target = "hero", mode = "melee" })
    t.eq(H.view("hero").health.hp, 500 - 22)
    t.ok(H.view("hero").conditions.prone ~= nil)
end)

H.test("Minotaur Skeleton: Gore after a 20-ft charge adds 2d8 Piercing and Prones a Large or smaller target", function()
    charge_fight("minotaur_skeleton", 11, { { 6, 5 }, { 7, 5 }, { 8, 5 }, { 9, 5 } })
    H.rig({ { 10 }, { 3, 4 }, { 5, 5 } })              -- 2d6+4 = 11, extra 2d8 = 10
    rules.apply("m", { kind = "attack", attack = "gore", target = "hero", mode = "melee" })
    t.eq(H.view("hero").health.hp, 500 - 21)
    t.ok(H.view("hero").conditions.prone ~= nil)
end)

H.test("Giant Elk: Ram after a 20-ft charge adds 2d4 Bludgeoning and Prones a Huge or smaller target", function()
    charge_fight("giant_elk", 13, { { 6, 5 }, { 7, 5 }, { 8, 5 }, { 9, 5 } })
    H.rig({ { 10 }, { 3, 4 }, { 2, 2 }, { 4, 4 } })    -- 2d6+4 = 11, 2d4 Radiant 4, extra 2d4 = 8
    rules.apply("m", { kind = "attack", attack = "ram", target = "hero", mode = "melee" })
    t.eq(H.view("hero").health.hp, 500 - 23)
    t.ok(H.view("hero").conditions.prone ~= nil)
end)

-- Riders with saves and durations (attack.lua apply_riders) -------------------------------------

H.test("Ettercap: the Poisoned from a Bite lasts until the start of the ettercap's next turn", function()
    MK.fight("ettercap", { hero_ac = 5 })
    H.rig({ { 19 }, { 1 }, { 1 } })
    rules.apply("m", { kind = "attack", attack = "bite", target = "hero", mode = "melee" })
    local ends = H.view("hero").conditions.poisoned.instances[1].ends
    t.eq(ends.at, "turn_start")
    t.eq(ends.of, "m")
end)

H.test("Merrow: the Poisoned from a Bite lasts until the end of the merrow's next turn", function()
    MK.fight("merrow", { hero_ac = 5 })
    H.rig({ { 19 }, { 1 } })
    rules.apply("m", { kind = "attack", attack = "bite", target = "hero", mode = "melee" })
    local ends = H.view("hero").conditions.poisoned.instances[1].ends
    t.eq(ends.at, "turn_end")
    t.eq(ends.of, "m")
end)

H.test("Ghast: a Claw that hits a non-Undead paralyses it on a failed CON save DC 10 (+4: rolls 1)", function()
    MK.fight("ghast", { hero_ac = 5 })
    H.rig({ { 15 }, { 3, 4 }, { 1 } })
    rules.apply("m", { kind = "attack", attack = "claw", target = "hero", mode = "melee" })
    t.ok(conditions.has(H.view("hero"), "paralyzed"))
end)

H.test("Ghast: a Claw cannot paralyse an Undead creature (no save is rolled)", function()
    MK.fight("ghast", { hero_ac = 5 })
    local view = H.view("hero")
    view.stats.creature_type = "undead"
    state.put(view, "stats")
    H.rig({ { 15 }, { 3, 4 } })
    rules.apply("m", { kind = "attack", attack = "claw", target = "hero", mode = "melee" })
    t.eq(conditions.has(H.view("hero"), "paralyzed"), false)
end)

H.test("Griffon: the grapple's escape DC is 14", function()
    MK.fight("griffon")
    H.rig({ { 19 }, { 1 } })
    rules.apply("m", { kind = "attack", attack = "rend", target = "hero", mode = "melee" })
    t.eq(H.view("hero").conditions.grappled.instances[1].dc, 14)
end)

H.test("Giant Constrictor Snake: the grapple's escape DC is 14", function()
    MK.fight("giant_constrictor_snake")
    H.rig({ { 2 }, { 8, 8 } })
    rules.apply("m", { kind = "attack", attack = "constrict", target = "hero" })
    t.eq(H.view("hero").conditions.grappled.instances[1].dc, 14)
end)

-- Flyby, Fire Aura and spellcasting -------------------------------------------------------------

H.test("Gargoyle: Flyby, flying out of the hero's reach provokes no Opportunity Attack", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "gargoyle", col = 5, row = 5 } } })
    H.activate("m")
    rules.apply("m", { kind = "move", path = squares({ { 6, 5 }, { 7, 5 } }) })
    t.eq(rules.pending(), nil, "no offer for the gargoyle")
end)

H.test("Azer Sentinel: Fire Aura does not fire while the azer is Incapacitated", function()
    fire_aura_fight()
    H.give("m", "incapacitated")
    H.rig({})                                           -- any roll would fail the rig
    t.ok((rules.apply("m", { kind = "end_turn" })))
    t.eq(H.view("hero").health.hp, H.view("hero").health.max)
end)

H.test("Cultist Fanatic: a free Command is offered, each use is spent, and a third is refused (2/Day)", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "cultist_fanatic", col = 5, row = 5 } } })
    H.activate("m")
    t.ok(H.find(rules.legal_actions("m"), { kind = "cast", spell = "command", free = true }) ~= nil)
    t.eq(features.left(H.view("m"), "spell_command"), 2)
    H.rig({ { 1 } })                                    -- the target's WIS save: 1 + 1 = 2, fails
    t.ok((rules.apply("m", { kind = "cast", spell = "command", target = "hero", free = true, command = "halt" })))
    t.eq(features.left(H.view("m"), "spell_command"), 1)
    H.rig({ { 1 } })
    H.patch("m", "res", { action = 1 })
    t.ok((rules.apply("m", { kind = "cast", spell = "command", target = "hero", free = true, command = "halt" })))
    t.eq(features.left(H.view("m"), "spell_command"), 0)
    H.patch("m", "res", { action = 1 })
    t.eq(select(2, rules.apply("m", { kind = "cast", spell = "command", target = "hero", free = true, command = "halt" })), "no_free_use")
end)

H.test("Cultist Fanatic: Light and Thaumaturgy have no spell data, so they are missing and not offered", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "cultist_fanatic", col = 5, row = 5 } } })
    H.activate("m")
    local casting = H.view("m").stats.spellcasting
    t.ok(has_entry(casting.missing, "light"))
    t.ok(has_entry(casting.missing, "thaumaturgy"))
    t.eq(H.find(rules.legal_actions("m"), { kind = "cast", spell = "light" }), nil)
end)

H.test("Druid: a 1/Day Longstrider is offered once and then spent", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "druid", col = 5, row = 5 } } })
    H.activate("m")
    t.ok(H.find(rules.legal_actions("m"), { kind = "cast", spell = "longstrider", free = true }) ~= nil)
    t.ok((rules.apply("m", { kind = "cast", spell = "longstrider", target = "m", free = true })))
    t.eq(features.left(H.view("m"), "spell_longstrider"), 0)
    H.patch("m", "res", { action = 1 })
    t.eq(select(2, rules.apply("m", { kind = "cast", spell = "longstrider", target = "m", free = true })), "no_free_use")
end)

H.test("Priest: Spirit Guardians 1/Day is offered, spent, and not offered again", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "priest", col = 5, row = 5 } } })
    H.activate("m")
    t.ok(H.find(rules.legal_actions("m"), { kind = "cast", spell = "spirit_guardians", free = true }) ~= nil)
    t.ok((rules.apply("m", { kind = "cast", spell = "spirit_guardians", free = true })))
    t.eq(features.left(H.view("m"), "spell_spirit_guardians"), 0)
    t.eq(H.find(rules.legal_actions("m"), { kind = "cast", spell = "spirit_guardians", free = true }), nil)
end)

-- Push, pull, second failures and Bloodied damage (attack.lua riders, monster_actions.lua) -----------

H.test("Bronze Dragon Wyrmling: a failed STR save (DC 12) pushes the hero 30 ft straight away and Prones it", function()
    MK.fight("bronze_dragon_wyrmling", { hero_at = { 7, 5 } })
    H.rig({ { 1 } })                                   -- 1 + the hero's STR save is under 12
    local ok, events = rules.apply("m", monster_action("repulsion_breath", { col = 6, row = 5 }))
    t.eq(ok, true, tostring(events))
    t.eq(H.view("hero").pos.col, 13, "6 squares straight away from the dragon")
    t.eq(H.view("hero").pos.row, 5)
    t.eq(H.named(events, "pushed")[1].feet, 30)
    t.ok(H.view("hero").conditions.prone ~= nil, "Prone after the push")
end)

H.test("Bronze Dragon Wyrmling: a Repulsion Breath the hero saves against neither pushes nor Prones it", function()
    MK.fight("bronze_dragon_wyrmling", { hero_at = { 7, 5 } })
    H.rig({ { 20 } })
    local ok, events = rules.apply("m", monster_action("repulsion_breath", { col = 6, row = 5 }))
    t.eq(ok, true, tostring(events))
    t.eq(H.view("hero").pos.col, 7)
    t.eq(H.view("hero").conditions.prone, nil)
    t.eq(#H.named(events, "pushed"), 0)
end)

H.test("Merrow: a Harpoon that hits a Large or smaller hero pulls it up to 15 ft toward the merrow, stopping beside it", function()
    MK.fight("merrow", { hero_ac = 5, hero_at = { 9, 5 } })
    H.rig({ { 15 }, { 3, 4 } })                        -- hit at 20 ft; 2d6+4 = 11
    local ok, events = rules.apply("m", { kind = "attack", attack = "harpoon", target = "hero", mode = "ranged" })
    t.eq(ok, true, tostring(events))
    t.eq(H.view("hero").pos.col, 7, "the Large merrow fills (5-6, 5-6): the hero stops at (7, 5), 10 ft")
    t.eq(H.named(events, "pulled")[1].feet, 10)
end)

H.test("Merrow: a Harpoon that misses pulls nothing", function()
    MK.fight("merrow", { hero_ac = 15, hero_at = { 9, 5 } })
    H.rig({ { 2 } })                                   -- 2 + 6 = 8 misses AC 15
    rules.apply("m", { kind = "attack", attack = "harpoon", target = "hero", mode = "ranged" })
    t.eq(H.view("hero").pos.col, 9)
end)

H.test("Swarm of Venomous Snakes: a Bite at full Hit Points deals 1d8+4 Piercing and 3d6 Poison (halved: the dwarf hero resists Poison)", function()
    MK.fight("swarm_of_venomous_snakes", { hero_ac = 5 })
    H.rig({ { 15 }, { 8 }, { 4, 4, 4 } })              -- hit; 8+4 = 12; 3d6 = 12, halved to 6
    local ok, events = rules.apply("m", { kind = "attack", attack = "bites", target = "hero", mode = "melee" })
    t.eq(ok, true, tostring(events))
    t.eq(H.named(events, "damage")[1].total, 18)
end)

H.test("Swarm of Venomous Snakes: Bloodied (18 of 36), a Bite deals 1d4+4 Piercing and still 3d6 Poison (halved)", function()
    MK.fight("swarm_of_venomous_snakes", { hero_ac = 5 })
    H.patch("m", "health", { hp = 18 })
    H.rig({ { 15 }, { 3 }, { 4, 4, 4 } })              -- hit; 3+4 = 7; 3d6 = 12, halved to 6
    local ok, events = rules.apply("m", { kind = "attack", attack = "bites", target = "hero", mode = "melee" })
    t.eq(ok, true, tostring(events))
    t.eq(H.named(events, "damage")[1].total, 13)
end)

H.test("Silver Dragon Wyrmling: a failed CON save (DC 13) on Paralyzing Breath leaves the hero Incapacitated, repeating", function()
    MK.fight("silver_dragon_wyrmling", { hero_at = { 7, 5 } })
    H.rig({ { 1 } })                                   -- 1 + the hero's CON save is under 13
    local ok, events = rules.apply("m", monster_action("paralyzing_breath", { col = 6, row = 5 }))
    t.eq(ok, true, tostring(events))
    local hero = H.view("hero")
    t.ok(hero.conditions.incapacitated ~= nil, "Incapacitated after the first failure")
    t.eq(hero.conditions.paralyzed, nil)
    t.eq(hero.conditions.incapacitated.instances[1].repeat_save.dc, 13)
    t.eq(hero.conditions.incapacitated.instances[1].repeat_save.ability, "con")
end)

H.test("Silver Dragon Wyrmling: a successful CON save (DC 13) on Paralyzing Breath applies no condition", function()
    MK.fight("silver_dragon_wyrmling", { hero_at = { 7, 5 } })
    H.rig({ { 20 } })
    local ok, events = rules.apply("m", monster_action("paralyzing_breath", { col = 6, row = 5 }))
    t.eq(ok, true, tostring(events))
    t.eq(H.view("hero").conditions.incapacitated, nil)
    t.eq(H.view("hero").conditions.paralyzed, nil)
end)

H.test("Silver Dragon Wyrmling: the hero's repeat save at the end of its next turn fails, so it is Paralyzed", function()
    MK.fight("silver_dragon_wyrmling", { hero_at = { 7, 5 } })
    H.rig({ { 1 } })
    rules.apply("m", monster_action("paralyzing_breath", { col = 6, row = 5 }))
    H.activate("hero")
    H.rig({ { 1 } })                                   -- the repeat save fails
    rules.end_turn("hero")
    local hero = H.view("hero")
    t.ok(hero.conditions.paralyzed ~= nil, "Paralyzed after the second failure")
    t.eq(hero.conditions.incapacitated, nil, "the first condition is replaced")
    t.eq(hero.conditions.paralyzed.instances[1].save.at, "turn_end", "repeats the save at the end of each turn")
end)

-- Effects the core does not run yet (PENDING; see requests-cr_2.md) ----------------------------

local PENDING_TESTS = {
    { "Animated Rug of Smothering: Smother's grapple replaces its damage; Blinded, Restrained, suffocation and damage each turn until the grapple ends (R6)" },
    { "Animated Rug of Smothering: Smother grapples a Medium or smaller creature only (grapple-linked conditions, R6)" },
    { "Centaur Trooper: Trampling Charge, Bonus Action, Recharge 5-6, moves through Medium creatures, Strength save DC 14 (R2)" },
    { "Cultist Fanatic: Spiritual Weapon 2/Day, a Bonus Action cast of a spell not in the Spellcasting list (R7)" },
    { "Ettercap: Web Strand restrains a Large or smaller creature until the web is destroyed (Dexterity save DC 12, R2, R6)" },
    { "Ettercap: Reel pulls a restrained creature 25 ft (R2)" },
    { "Gelatinous Cube: Engulf, Dexterity save DC 12, engulfed creatures suffocate and take 3d6 Acid each turn (R2, R8)" },
    { "Gelatinous Cube: Ooze Cube holds up to four Medium creatures; Transparent noticing check (R8)" },
    { "Ghast: Stench, Constitution save DC 10 for each creature starting its turn within 5 ft (R2 aura, R6)" },
    { "Gibbering Mouther: Gibbering, Wisdom save DC 10 for creatures within 20 ft that start a turn (R2)" },
    { "Mimic: Shape-Shift and Adhesive (R8)" },
    { "Mimic: a Bite on a grappled creature deals 2d8+3 Piercing (damage variant, R6)" },
    { "Ochre Jelly: Split, a Reaction when Bloodied or hit by Lightning or Slashing damage (R2)" },
    { "Priest: Divine Aid 3/Day, a Bonus Action cast of Bless, Dispel Magic, Healing Word or Lesser Restoration (R7)" },
    { "Sea Hag: Death Glare, Recharge 5-6, Wisdom save DC 11 on a Frightened creature, 0 HP at 20 or fewer (R2; not in the data)" },
    { "Sea Hag: Vile Appearance, Frightened aura within 30 ft (R2, R8)" },
    { "Sea Hag: Coven Magic and Illusory Appearance (R7)" },
    { "Allosaurus: Claws' charge (30 ft) Prones and adds one Bite (R6 charge)" },
    { "Wererat: Bite curses a Humanoid on a failed Constitution save DC 11 (R6 save riders)" },
    { "Wererat: Bite is form-limited (Rat or Hybrid form) and Shape-Shift (R8)" },
    { "Will-o'-Wisp: Consume Life, a Bonus Action on a 0 HP creature within 5 ft: Constitution DC 10, the wisp regains 3d6 HP (R2)" },
    { "Will-o'-Wisp: Vanish, Incorporeal Movement and Ephemeral (R8)" },
}

for _, entry in ipairs(PENDING_TESTS) do
    H.test("PENDING " .. entry[1], function()
        pending(entry[1])
    end)
end
