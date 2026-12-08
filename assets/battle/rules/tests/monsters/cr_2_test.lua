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

-- Effects the core does not run yet (PENDING; see requests-cr_2.md) ----------------------------

local PENDING_TESTS = {
    { "Animated Rug of Smothering: Smother's grapple replaces its damage; Blinded, Restrained, suffocation and damage each turn until the grapple ends (R6)" },
    { "Animated Rug of Smothering: Smother grapples a Medium or smaller creature only (grapple-linked conditions, R6)" },
    { "Ankheg: Acid Spray, a 30-foot line, Dexterity save DC 12, half on a success, Recharge 6 (R2)" },
    { "Black Dragon Wyrmling: Acid Breath, a 15-foot line, Recharge 5-6, Dexterity save DC 11, 5d8 Acid (R2)" },
    { "Bronze Dragon Wyrmling: Lightning Breath, a 40-foot line, Recharge 5-6, Dexterity save DC 12 (R2)" },
    { "Bronze Dragon Wyrmling: Repulsion Breath pushes 30 ft and Prones on a failed Strength save DC 12 (R2, R6)" },
    { "Centaur Trooper: Trampling Charge, Bonus Action, Recharge 5-6, moves through Medium creatures, Strength save DC 14 (R2)" },
    { "Cultist Fanatic: Spellcasting DC 12 and Spiritual Weapon 2/Day (R7)" },
    { "Druid: Spellcasting DC 13 with the listed spells per day (R7)" },
    { "Ettercap: Poisoned until the start of its next turn (R6 durations)" },
    { "Ettercap: Web Strand restrains a Large or smaller creature until the web is destroyed (Dexterity save DC 12, R2, R6)" },
    { "Ettercap: Reel pulls a restrained creature 25 ft (R2)" },
    { "Gargoyle: Flyby, no Opportunity Attack when it flies out of reach (R5)" },
    { "Gelatinous Cube: Engulf, Dexterity save DC 12, engulfed creatures suffocate and take 3d6 Acid each turn (R2, R8)" },
    { "Gelatinous Cube: Ooze Cube holds up to four Medium creatures; Transparent noticing check (R8)" },
    { "Ghast: Stench, Constitution save DC 10 for each creature starting its turn within 5 ft (R2 aura, R6)" },
    { "Ghast: Claw paralyses a non-Undead creature on a failed Constitution save DC 10 (R6 save riders)" },
    { "Gibbering Mouther: Blinding Spittle, Recharge 5-6, Dexterity DC 10, 10-ft sphere within 30 ft (R2)" },
    { "Gibbering Mouther: Gibbering, Wisdom save DC 10 for creatures within 20 ft that start a turn (R2)" },
    { "Green Dragon Wyrmling: Poison Breath, a 15-foot cone, Recharge 5-6, Constitution DC 11, 6d6 Poison (R2)" },
    { "Griffon: the grapple's escape DC 14 (R6 escape_dc)" },
    { "Giant Constrictor Snake: the grapple's escape DC 14 (R6 escape_dc)" },
    { "Merrow: Harpoon pulls a Large or smaller target 15 ft (R6 pull)" },
    { "Merrow: Bite poisons until the end of its next turn (R6 durations)" },
    { "Mimic: Shape-Shift and Adhesive (R8)" },
    { "Mimic: a Bite on a grappled creature deals 2d8+3 Piercing (damage variant, R6)" },
    { "Ochre Jelly: Split, a Reaction when Bloodied or hit by Lightning or Slashing damage (R2)" },
    { "Priest: Spellcasting DC 13, Spirit Guardians 1/Day and Divine Aid 3/Day (R7)" },
    { "Sea Hag: Death Glare, Recharge 5-6, Wisdom save DC 11 on a Frightened creature (R2)" },
    { "Sea Hag: Vile Appearance, Frightened aura within 30 ft (R2, R8)" },
    { "Sea Hag: Coven Magic and Illusory Appearance (R7)" },
    { "Silver Dragon Wyrmling: Cold Breath, a 15-foot cone, Recharge 5-6, Constitution DC 13, 4d8 Cold (R2)" },
    { "Silver Dragon Wyrmling: Paralyzing Breath, two failures and repeated saves (R2, R6)" },
    { "Minotaur Skeleton: Gore's charge (20 ft) adds 2d8 Piercing and Prones a Large or smaller creature (R6 charge)" },
    { "Allosaurus: Claws' charge (30 ft) Prones and adds one Bite (R6 charge)" },
    { "Giant Boar: Gore's charge (20 ft) adds 2d6 Piercing and Prones (R6 charge)" },
    { "Giant Elk: Ram's charge (20 ft) adds 2d4 Bludgeoning and Prones (R6 charge)" },
    { "Rhinoceros: Gore's charge (20 ft) adds 2d8 Piercing and Prones (R6 charge)" },
    { "Swarm of Venomous Snakes: Bloodied Bites deal 1d4+4 Piercing instead (damage variant, R6)" },
    { "Wererat: Bite curses a Humanoid on a failed Constitution save DC 11 (R6 save riders)" },
    { "Wererat: Bite is form-limited (Rat or Hybrid form) and Shape-Shift (R8)" },
    { "White Dragon Wyrmling: Cold Breath, a 15-foot cone, Recharge 5-6, Constitution DC 12, 5d8 Cold (R2)" },
    { "Will-o'-Wisp: Consume Life, a Bonus Action on a 0 HP creature within 5 ft: Constitution DC 10, the wisp regains 3d6 HP (R2)" },
    { "Will-o'-Wisp: Vanish, Incorporeal Movement and Ephemeral (R8)" },
    { "Azer Sentinel: Fire Aura does not fire while the azer is Incapacitated (the cr_5_8 fire_aura hook has no such check, requests-cr_2.md)" },
}

for _, entry in ipairs(PENDING_TESTS) do
    H.test("PENDING " .. entry[1], function()
        pending(entry[1])
    end)
end
