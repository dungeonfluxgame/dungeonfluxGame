-- Challenge Rating 3 and 4 stat blocks (data/monsters/cr_3_4.lua; trait code rules/features/monsters/cr_3_4.lua).
local H = require("rules.tests.helper")
local MK = require("rules.tests.monsters.kit")
local rules = require("rules")
local state = require("rules.state")

H.test("cr_3_4 data: every stat block is complete and consistent (hp = hit dice average, saves, PB)", function()
    t.eq(MK.check_band("cr_3_4"), {})
end)

H.test("cr_3_4: 41 stat blocks", function()
    local count = 0
    for _ in pairs(require("data.monsters.cr_3_4")) do count = count + 1 end
    t.eq(count, 41)
end)

-- The numbers printed in the SRD text (AC, HP, Initiative, Speed, abilities, CR, XP) of every stat block.
local PRINTED = {
    ankylosaurus = { 15, 68, 0, 30, { 19, 11, 15, 2, 12, 5 }, "3", 700 },
    archelon = { 17, 90, 3, 20, { 18, 16, 13, 4, 14, 6 }, "4", 1100 },
    basilisk = { 15, 52, -1, 20, { 16, 8, 15, 2, 8, 7 }, "3", 700 },
    bearded_devil = { 13, 58, 2, 30, { 16, 15, 15, 9, 11, 14 }, "3", 700 },
    black_pudding = { 7, 68, -3, 20, { 16, 5, 16, 1, 6, 1 }, "4", 1100 },
    blue_dragon_wyrmling = { 17, 65, 2, 30, { 17, 10, 15, 12, 11, 15 }, "3", 700 },
    bugbear_stalker = { 15, 65, 2, 30, { 17, 14, 14, 11, 12, 11 }, "3", 700 },
    chuul = { 16, 76, 0, 30, { 19, 10, 16, 5, 11, 5 }, "4", 1100 },
    couatl = { 19, 60, 5, 30, { 16, 20, 17, 18, 20, 18 }, "4", 1100 },
    doppelganger = { 14, 52, 4, 30, { 11, 18, 14, 11, 12, 14 }, "3", 700 },
    elephant = { 12, 76, -1, 40, { 22, 9, 17, 3, 11, 6 }, "4", 1100 },
    ettin = { 12, 85, -1, 40, { 21, 8, 17, 6, 10, 8 }, "4", 1100 },
    ghost = { 11, 45, 1, 5, { 7, 13, 10, 10, 12, 17 }, "4", 1100 },
    giant_scorpion = { 15, 52, 1, 40, { 16, 13, 15, 1, 9, 3 }, "3", 700 },
    gold_dragon_wyrmling = { 17, 60, 4, 30, { 19, 14, 17, 14, 11, 16 }, "3", 700 },
    green_hag = { 17, 82, 1, 30, { 18, 12, 16, 13, 14, 14 }, "3", 700 },
    guard_captain = { 18, 75, 4, 30, { 18, 14, 16, 12, 14, 13 }, "4", 1100 },
    hell_hound = { 15, 58, 1, 50, { 17, 12, 14, 6, 13, 6 }, "3", 700 },
    hippopotamus = { 14, 82, -2, 30, { 21, 7, 15, 2, 12, 4 }, "4", 1100 },
    hobgoblin_captain = { 17, 58, 4, 30, { 15, 14, 14, 12, 10, 13 }, "3", 700 },
    incubus = { 15, 66, 3, 30, { 8, 17, 13, 15, 12, 20 }, "4", 1100 },
    killer_whale = { 12, 90, 2, 5, { 19, 14, 13, 3, 12, 7 }, "3", 700 },
    knight = { 18, 52, 0, 30, { 16, 11, 14, 11, 11, 15 }, "3", 700 },
    lamia = { 13, 97, 1, 40, { 16, 13, 15, 14, 15, 16 }, "4", 1100 },
    manticore = { 14, 68, 3, 30, { 17, 16, 17, 7, 12, 8 }, "3", 700 },
    minotaur_of_baphomet = { 14, 85, 0, 40, { 18, 11, 16, 6, 16, 9 }, "3", 700 },
    mummy = { 11, 58, -1, 20, { 16, 8, 15, 6, 12, 12 }, "3", 700 },
    nightmare = { 13, 68, 2, 60, { 18, 15, 16, 10, 13, 15 }, "3", 700 },
    owlbear = { 13, 59, 1, 40, { 20, 12, 17, 3, 12, 7 }, "3", 700 },
    phase_spider = { 14, 45, 3, 30, { 15, 16, 12, 6, 10, 6 }, "3", 700 },
    red_dragon_wyrmling = { 17, 75, 2, 30, { 19, 10, 17, 12, 11, 15 }, "4", 1100 },
    succubus = { 15, 71, 3, 30, { 8, 17, 13, 15, 12, 20 }, "4", 1100 },
    tough_boss = { 16, 82, 2, 30, { 17, 14, 16, 11, 10, 11 }, "4", 1100 },
    vampire_familiar = { 15, 65, 5, 30, { 17, 16, 15, 10, 10, 14 }, "3", 700 },
    warrior_veteran = { 17, 65, 3, 30, { 16, 13, 14, 10, 11, 10 }, "3", 700 },
    wereboar = { 15, 97, 2, 30, { 17, 10, 15, 10, 11, 8 }, "4", 1100 },
    weretiger = { 12, 120, 2, 30, { 17, 15, 16, 10, 13, 11 }, "4", 1100 },
    werewolf = { 15, 71, 4, 30, { 16, 14, 14, 10, 11, 10 }, "3", 700 },
    wight = { 14, 82, 4, 30, { 15, 14, 16, 10, 13, 15 }, "3", 700 },
    winter_wolf = { 13, 75, 1, 50, { 18, 13, 14, 7, 12, 8 }, "3", 700 },
}

local ids = {}
for id in pairs(PRINTED) do ids[#ids + 1] = id end
table.sort(ids)
for _, id in ipairs(ids) do
    H.test(id .. ": stat block as printed (AC, HP, Initiative, Speed, abilities, CR, XP)", function()
        local m = require("data.monsters.cr_3_4")[id]
        local a = m.abilities
        t.eq({ m.ac, m.hp, m.initiative, m.speed, { a.str, a.dex, a.con, a.int, a.wis, a.cha }, m.cr, m.xp },
            PRINTED[id])
    end)
end

MK.attack_tests("cr_3_4")

-- Every die shows 1 except the d20s, which show `d20` (the kit's lows, copied: the kit keeps it local).
local function lows(d20)
    local function faces(count, sides)
        local out = {}
        for i = 1, count do out[i] = sides == 20 and d20 or 1 end
        return out
    end
    host.roll = faces
    local answers, serial = {}, 0
    host.request_draw = function(_, _, spec)
        serial = serial + 1
        answers[serial] = faces(spec.count, spec.sides)
        return serial
    end
    host.draw_result = function(id) return answers[id] end
end

local function set_ac(id, ac)
    local view = H.view(id)
    view.stats.ac = ac
    state.put(view, "stats")
end

-- The first melee attack of a combatant (its entry, with to_hit).
local function melee_entry(view)
    for _, attack in ipairs(view.stats.attacks) do
        if attack.melee and not attack.save then return attack end
    end
end

---------------------------------------------------------------- Corrosive Form (Black Pudding p. 265)

H.test("Black Pudding: Corrosive Form deals 1d8 Acid to a creature that hits it in melee", function()
    MK.fight("black_pudding")
    local hero = H.view("hero")
    local entry = melee_entry(hero)
    H.activate("hero")
    lows(19)
    local ok = rules.apply("hero", { kind = "attack", attack = entry.id, target = "m", mode = "melee" })
    t.ok(ok)
    t.eq(H.view("hero").health.max - H.view("hero").health.hp, 1)
end)

H.test("Black Pudding: Corrosive Form takes nothing on a miss", function()
    MK.fight("black_pudding")
    local entry = melee_entry(H.view("hero"))
    H.activate("hero")
    lows(1)
    rules.apply("hero", { kind = "attack", attack = entry.id, target = "m", mode = "melee" })
    t.eq(H.view("hero").health.hp, H.view("hero").health.max)
end)

H.test("Black Pudding: Corrosive Form does not trigger on its own attack", function()
    MK.fight("black_pudding")
    lows(19)
    local ok = rules.apply("m", { kind = "attack", attack = "dissolving_pseudopod", target = "hero" })
    t.ok(ok)
    t.eq(H.view("m").health.hp, 68)
end)

---------------------------------------------------------------- Aura of Authority (Hobgoblin Captain p. 299)

H.test("Hobgoblin Captain: Aura of Authority gives an ally within 10 ft Advantage on its attack", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "hobgoblin_captain", col = 5, row = 5 },
        { id = "pal", kind = "knight", col = 4, row = 6 } } })
    H.activate("pal")
    H.rig({ { 3, 17 }, { 4, 4 }, { 3 } })
    local _, events = rules.apply("pal", { kind = "attack", attack = "greatsword", target = "hero", mode = "melee" })
    local roll = H.named(events, "attack_roll")[1]
    t.eq(roll.roll_mode, "advantage")
    t.eq(roll.kept, 17)
end)

H.test("Hobgoblin Captain: Aura of Authority gives the hobgoblin itself Advantage on attacks", function()
    MK.fight("hobgoblin_captain")
    H.rig({ { 3, 17 }, { 4, 4 }, { 3 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "greatsword", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "advantage")
end)

H.test("Hobgoblin Captain: Aura of Authority gives an ally within 10 ft Advantage on a save", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "hobgoblin_captain", col = 5, row = 5 },
        { id = "pal", kind = "knight", col = 4, row = 6 } } })
    local result = require("rules.saves").roll(H.ctx(), H.view("pal"), "wis", 10, { reason = "poison" })
    t.eq(result.mode, "advantage")
    H.place("pal", 14, 14)
    result = require("rules.saves").roll(H.ctx(), H.view("pal"), "wis", 10, { reason = "poison" })
    t.eq(result.mode, "normal")
end)

H.test("Hobgoblin Captain: Aura of Authority reaches no creature beyond 10 ft", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "hobgoblin_captain", col = 9, row = 5 },
        { id = "pal", kind = "knight", col = 4, row = 6 } } })
    H.activate("pal")
    H.rig({ { 11 }, { 4, 4 }, { 3 } })
    local _, events = rules.apply("pal", { kind = "attack", attack = "greatsword", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Hobgoblin Captain: Aura of Authority ends while the hobgoblin is Incapacitated", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "hobgoblin_captain", col = 5, row = 5 },
        { id = "pal", kind = "knight", col = 4, row = 6 } } })
    H.give("m", "incapacitated")
    H.activate("pal")
    H.rig({ { 11 }, { 4, 4 }, { 3 } })
    local _, events = rules.apply("pal", { kind = "attack", attack = "greatsword", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Hobgoblin Captain: 20 arrows; a shot uses one", function()
    MK.fight("hobgoblin_captain", { hero_at = { 7, 5 } })
    t.eq(H.view("m").res.ammunition.arrow, 20)
    lows(19)
    rules.apply("m", { kind = "attack", attack = "longbow", target = "hero", mode = "ranged" })
    t.eq(H.view("m").res.ammunition.arrow, 19)
end)

---------------------------------------------------------------- Parry (Knight p. 302, Warrior Veteran p. 337)

-- A knight at AC 10 hit by the hero's melee attack: the hero's d20 is set so the attack's total is `total`.
local function parry_swing(total, reaction)
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "knight", col = 5,
        row = 5 } } })
    set_ac("m", 10)
    H.patch("m", "res", { reaction = reaction })
    H.activate("hero")
    local entry = melee_entry(H.view("hero"))
    lows(total - entry.to_hit)
    local _, events = rules.apply("hero", { kind = "attack", attack = entry.id, target = "m", mode = "melee" })
    return events
end

H.test("Knight: Parry turns a hit that +2 AC stops into a miss and spends the Reaction", function()
    local events = parry_swing(11, 1)
    t.eq(H.named(events, "attack_roll")[1].hit, false)
    t.eq(#H.named(events, "parry"), 1)
    t.eq(#H.named(events, "damage"), 0)
    t.eq(H.view("m").res.reaction, 0)
end)

H.test("Knight: Parry needs a Reaction; without one the hit lands", function()
    local events = parry_swing(11, 0)
    t.eq(H.named(events, "attack_roll")[1].hit, true)
    t.eq(#H.named(events, "parry"), 0)
end)

H.test("Knight: Parry does not stop a hit that clears AC + 2", function()
    local events = parry_swing(12, 1)
    t.eq(H.named(events, "attack_roll")[1].hit, true)
    t.eq(#H.named(events, "parry"), 0)
    t.eq(H.view("m").res.reaction, 1)
end)

H.test("Knight: a natural 20 still hits through Parry", function()
    local events = parry_swing(20, 1)
    t.eq(H.named(events, "attack_roll")[1].hit, true)
    t.eq(#H.named(events, "parry"), 0)
end)

---------------------------------------------------------------- Pack Tactics and Sunlight Sensitivity (core)

H.test("Hell Hound: Pack Tactics gives Advantage with an ally beside the target", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "hell_hound", col = 5, row = 5 }, { id = "pal", kind = "hell_hound", col = 4, row = 6 } } })
    H.activate("m")
    H.rig({ { 3, 17 }, { 4 }, { 3 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "bite", target = "hero" })
    local roll = H.named(events, "attack_roll")[1]
    t.eq(roll.roll_mode, "advantage")
    t.eq(roll.kept, 17)
end)

H.test("Hell Hound: no Pack Tactics when the ally is Incapacitated", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "hell_hound", col = 5, row = 5 }, { id = "pal", kind = "hell_hound", col = 4, row = 6 } } })
    H.give("pal", "incapacitated")
    H.activate("m")
    H.rig({ { 11 }, { 4 }, { 3 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "bite", target = "hero" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Wight: Sunlight Sensitivity gives Disadvantage on an attack in sunlight", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "wight", col = 5,
        row = 5 } },
        lighting = "sunlight" })
    H.activate("m")
    H.rig({ { 15, 18 }, { 4 }, { 4 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "necrotic_sword", target = "hero" })
    local roll = H.named(events, "attack_roll")[1]
    t.eq(roll.roll_mode, "disadvantage")
    t.eq(roll.kept, 15)
end)

H.test("Wight: no Disadvantage out of sunlight", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "wight", col = 5,
        row = 5 } } })
    H.activate("m")
    H.rig({ { 18 }, { 4 }, { 4 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "necrotic_sword", target = "hero" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

---------------------------------------------------------------- Magic Resistance (Bearded Devil, shared trait)

H.test("Bearded Devil: Magic Resistance gives Advantage on a save against a spell", function()
    MK.fight("bearded_devil")
    local result = require("rules.saves").roll(H.ctx(), H.view("m"), "con", 10, { reason = "sacred_flame" })
    t.eq(result.mode, "advantage")
end)

H.test("Bearded Devil: Magic Resistance gives no Advantage on a save that is not against a spell", function()
    MK.fight("bearded_devil")
    local result = require("rules.saves").roll(H.ctx(), H.view("m"), "con", 10, { reason = "poison" })
    t.eq(result.mode, "normal")
end)

---------------------------------------------------------------- Bonus Action options and counts (core)

H.test("Vampire Familiar: Deathless Agility offers Disengage as a Bonus Action", function()
    MK.fight("vampire_familiar")
    t.ok(H.find(rules.legal_actions("m"), { kind = "disengage", bonus_action = true }) ~= nil)
end)

H.test("Vampire Familiar: no Deathless Agility once its Bonus Action is spent", function()
    MK.fight("vampire_familiar")
    H.patch("m", "res", { bonus_action = 0 })
    t.eq(H.find(rules.legal_actions("m"), { kind = "disengage", bonus_action = true }), nil)
end)

H.test("Bugbear Stalker: six javelins; a throw uses one", function()
    MK.fight("bugbear_stalker", { hero_at = { 7, 5 } })
    t.eq(H.view("m").res.thrown.javelin, 6)
    lows(19)
    rules.apply("m", { kind = "attack", attack = "javelin", target = "hero", mode = "ranged" })
    t.eq(H.view("m").res.thrown.javelin, 5)
end)

H.test("Guard Captain: six javelins carried", function()
    MK.fight("guard_captain", { hero_at = { 7, 5 } })
    t.eq(H.view("m").res.thrown.javelin, 6)
end)

local conditions = require("rules.conditions")
local features = require("rules.features")

---------------------------------------------------------------- Breath weapons and visages (SRD p. 254: Saving Throw effects, Recharge)

-- The monster's area action `id` with `foe` among the creatures it would hit (the option carries the aim).
local function area_option(id, foe)
    for _, option in ipairs(rules.legal_actions("m")) do
        if option.kind == "monster_action" and option.action == id then
            for _, name in ipairs(option.foes or {}) do
                if name == foe then return option end
            end
        end
    end
    return nil
end

local function faces(count, face)
    local out = {}
    for i = 1, count do out[i] = face end
    return out
end

-- A breath of `count`d`sides` (its damage rolled first, then the hero's save): a failed save (a 2) takes all of
-- it, a success (a 19) half, and the breath recharges only on a 5 or 6 (Recharge 5-6, a d6 at the turn start).
local function breath_tests(kind, id, label, count, sides, hero_at, dc_note)
    H.test(label .. ": a failed save (" .. dc_note .. ") takes all " .. count * sides .. " damage", function()
        MK.fight(kind, { hero_at = hero_at })
        local breath = area_option(id, "hero")
        t.ok(breath ~= nil, "the hero is in the area")
        H.rig({ faces(count, sides), { 2 } })
        local ok, events = rules.apply("m", breath)
        t.eq(ok, true)
        t.eq(H.named(events, "damage")[1].total, count * sides)
        t.eq(features.left(H.view("m"), id), 0, "the breath is spent")
        t.eq(select(2, rules.apply("m", breath)), "recharging", "and refused while it recharges")
    end)
    H.test(label .. ": a successful save (" .. dc_note .. ") takes half", function()
        MK.fight(kind, { hero_at = hero_at })
        H.rig({ faces(count, sides), { 19 } })
        local _, events = rules.apply("m", area_option(id, "hero"))
        t.eq(H.named(events, "damage")[1].total, count * sides // 2)
    end)
    H.test(label .. ": Recharge 5-6 refills on a 5, not on a 4", function()
        MK.fight(kind, { hero_at = hero_at })
        H.rig({ faces(count, sides), { 2 } })
        rules.apply("m", area_option(id, "hero"))
        H.rig({ { 4 } })
        H.activate("m")
        t.eq(features.left(H.view("m"), id), 0, "a 4 leaves it spent")
        H.rig({ { 5 } })
        H.activate("m")
        t.eq(features.left(H.view("m"), id), 1, "a 5 refills it")
    end)
end

breath_tests("blue_dragon_wyrmling", "lightning_breath", "Blue Dragon Wyrmling: Lightning Breath, 30-ft line, DEX DC 12",
    6, 6, { 7, 5 }, "DC 12")
breath_tests("gold_dragon_wyrmling", "fire_breath", "Gold Dragon Wyrmling: Fire Breath, 15-ft cone, DEX DC 13",
    4, 10, { 7, 5 }, "DC 13")
breath_tests("red_dragon_wyrmling", "fire_breath", "Red Dragon Wyrmling: Fire Breath, 15-ft cone, DEX DC 13",
    7, 6, { 7, 5 }, "DC 13")
breath_tests("hell_hound", "fire_breath", "Hell Hound: Fire Breath, 15-ft cone, DEX DC 12",
    5, 6, { 7, 5 }, "DC 12")
breath_tests("winter_wolf", "cold_breath", "Winter Wolf: Cold Breath, 15-ft cone, CON DC 12",
    4, 8, { 7, 5 }, "DC 12")

H.test("Blue Dragon Wyrmling: the line reaches no hero 35 ft away (limit)", function()
    MK.fight("blue_dragon_wyrmling", { hero_at = { 12, 5 } })
    t.eq(area_option("lightning_breath", "hero"), nil)
end)

H.test("Doppelganger: Unsettling Visage frightens a hero that fails its WIS save (DC 12)", function()
    MK.fight("doppelganger")
    local visage = area_option("unsettling_visage", "hero")
    t.ok(visage ~= nil, "the hero is in the 15-ft Emanation")
    H.rig({ { 2 } })
    t.eq(rules.apply("m", visage), true)
    t.ok(conditions.has(H.view("hero"), "frightened"), "frightened")
end)

H.test("Doppelganger: Unsettling Visage does not frighten a hero that passes its WIS save", function()
    MK.fight("doppelganger")
    H.rig({ { 19 } })
    rules.apply("m", area_option("unsettling_visage", "hero"))
    t.ok(not conditions.has(H.view("hero"), "frightened"), "not frightened")
end)

H.test("Doppelganger: Unsettling Visage recharges on a 6 only", function()
    MK.fight("doppelganger")
    H.rig({ { 2 } })
    rules.apply("m", area_option("unsettling_visage", "hero"))
    t.eq(features.left(H.view("m"), "unsettling_visage"), 0)
    H.rig({ { 5 } })
    H.activate("m")
    t.eq(features.left(H.view("m"), "unsettling_visage"), 0, "a 5 leaves it spent")
    H.rig({ { 6 } })
    H.activate("m")
    t.eq(features.left(H.view("m"), "unsettling_visage"), 1, "a 6 refills it")
end)

H.test("Ghost: Horrific Visage deals 2d6+3 Psychic and Frightens a hero that fails its WIS save (DC 13)", function()
    MK.fight("ghost", { hero_at = { 7, 5 } })
    H.rig({ { 3, 4 }, { 2 } })
    local _, events = rules.apply("m", area_option("horrific_visage", "hero"))
    t.eq(H.named(events, "damage")[1].total, 10)
    t.ok(conditions.has(H.view("hero"), "frightened"), "frightened")
    local turn = H.view("m").res.turn_count
    t.eq(H.view("hero").conditions.frightened.instances[1].ends.at, "turn_start", "until the ghost's next turn starts")
    conditions.expire(H.ctx(), "turn_start", "m", turn)
    t.ok(conditions.has(H.view("hero"), "frightened"), "still Frightened before the ghost's next turn starts")
    conditions.expire(H.ctx(), "turn_start", "m", turn + 1)
    t.ok(not conditions.has(H.view("hero"), "frightened"), "not Frightened once it starts")
end)

H.test("Mummy: Dreadful Glare Frightens a hero that fails its WIS save, until the end of the mummy's next turn", function()
    MK.fight("mummy")
    local glare = H.find(rules.legal_actions("m"), { kind = "monster_action", action = "dreadful_glare", target = "hero" })
    t.ok(glare ~= nil, "the hero is within 60 ft")
    H.rig({ { 2 } })
    t.eq(rules.apply("m", glare), true)
    local turn = H.view("m").res.turn_count
    t.eq(H.view("hero").conditions.frightened.instances[1].ends, { at = "turn_end", of = "m", turn = turn + 1 })
    conditions.expire(H.ctx(), "turn_end", "m", turn)
    t.ok(conditions.has(H.view("hero"), "frightened"), "still Frightened at the end of this turn")
    conditions.expire(H.ctx(), "turn_end", "m", turn + 1)
    t.ok(not conditions.has(H.view("hero"), "frightened"), "ends at the end of its next turn")
end)

---------------------------------------------------------------- Condition riders on attacks (SRD p. 254)

H.test("Winter Wolf: a Bite that hits knocks a Large or smaller hero Prone", function()
    MK.fight("winter_wolf")
    H.rig({ { 19 }, { 3, 3 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "bite", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].hit, true)
    t.ok(conditions.has(H.view("hero"), "prone"), "prone")
end)

H.test("Giant Scorpion: a Claw that hits Grapples a Large or smaller hero (escape DC 13)", function()
    MK.fight("giant_scorpion")
    H.rig({ { 19 }, { 4 } })
    rules.apply("m", { kind = "attack", attack = "claw", target = "hero", mode = "melee" })
    t.ok(conditions.has(H.view("hero"), "grappled"), "grappled")
    t.eq(H.view("hero").conditions.grappled.instances[1].dc, 13, "escape DC 13")
end)

H.test("Couatl: a failed Strength save (DC 15) Grapples and Restrains a Medium hero", function()
    MK.fight("couatl")
    H.rig({ { 2 }, { 3 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "constrict", target = "hero" })
    t.eq(H.named(events, "saving_throw")[1].dc, 15)
    t.ok(conditions.has(H.view("hero"), "grappled"), "grappled")
    t.ok(conditions.has(H.view("hero"), "restrained"), "restrained")
end)

H.test("Bearded Devil: Beard poisons a hit until the start of the devil's next turn", function()
    MK.fight("bearded_devil")
    H.rig({ { 19 }, { 4 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "beard", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].hit, true)
    local turn = H.view("m").res.turn_count
    t.eq(H.view("hero").conditions.poisoned.instances[1].ends, { at = "turn_start", of = "m", turn = turn + 1 })
    conditions.expire(H.ctx(), "turn_start", "m", turn + 1)
    t.ok(not conditions.has(H.view("hero"), "poisoned"), "not poisoned once the devil's next turn starts")
end)

---------------------------------------------------------------- Spellcasting: free casts (SRD p. 254, rules/features/HOOKS.md)

H.test("Couatl: Sleep, 1/Day, is offered as a free cast and its use is spent", function()
    MK.fight("couatl")
    local sleep = H.find(rules.legal_actions("m"), { kind = "cast", spell = "sleep", free = true })
    t.ok(sleep ~= nil, "offered")
    t.eq(rules.apply("m", sleep), true)
    t.eq(features.left(H.view("m"), "spell_sleep"), 0, "its one use is spent")
    t.eq(H.find(rules.legal_actions("m"), { kind = "cast", spell = "sleep", free = true }), nil,
        "not offered again that day")
end)

H.test("Green Hag: Invisibility is an at-will free cast; the spells with no data are missing", function()
    MK.fight("green_hag")
    t.ok(H.find(rules.legal_actions("m"), { kind = "cast", spell = "invisibility", free = true }) ~= nil,
        "offered at will")
    t.eq(H.view("m").res.uses.spell_invisibility, nil, "at will: no use is spent")
    t.eq(H.view("m").stats.spellcasting.missing, { "dancing_lights", "disguise_self", "minor_illusion" })
end)

H.test("Incubus: Hypnotic Pattern, 1/Day, is offered as a free cast and its use is spent", function()
    MK.fight("incubus")
    local pattern = H.find(rules.legal_actions("m"), { kind = "cast", spell = "hypnotic_pattern", free = true })
    t.ok(pattern ~= nil, "offered")
    t.eq(rules.apply("m", pattern), true)
    t.eq(features.left(H.view("m"), "spell_hypnotic_pattern"), 0, "its one use is spent")
end)

H.test("Succubus: Charm (Dominate Person) is offered as an at-will free cast, with no use spent", function()
    MK.fight("succubus", { hero_at = { 7, 5 } })
    t.ok(H.find(rules.legal_actions("m"), { kind = "cast", spell = "dominate_person", free = true }) ~= nil, "offered")
    t.eq(H.view("m").res.uses.spell_dominate_person, nil, "at will: no use is spent")
end)

H.test("Lamia: Disguise Self, Minor Illusion, Geas, Major Image and Scrying have no spell data, so none is offered",
    function()
        MK.fight("lamia")
        t.eq(H.view("m").stats.spellcasting.missing,
            { "disguise_self", "minor_illusion", "geas", "major_image", "scrying" })
    end)

---------------------------------------------------------------- Riders and charges live (SRD pp. 254, 290, 299, 338, 348)

-- A charge: the monster starts at `from` on row 5, is activated, then closes to `to`; the hero stands at `hero`.
local function charge(kind, from, to, hero)
    H.start({ heroes = { { id = "hero", col = hero, row = 5 } }, monsters = { { id = "m", kind = kind, col = from, row = 5 } } })
    H.patch("hero", "health", { hp = 500, max = 500 })
    set_ac("hero", 5)
    H.activate("m")
    H.place("m", to, 5)
end

H.test("Gold Dragon Wyrmling: Weakening Breath, a failed Strength save (DC 13) gives Disadvantage on Strength tests "
    .. "and subtracts 1d4 from damage, repeated at the end of each of its turns", function()
    MK.fight("gold_dragon_wyrmling", { hero_at = { 7, 5 } })
    H.rig({ { 2 } })
    local _, events = rules.apply("m", area_option("weakening_breath", "hero"))
    t.eq(H.named(events, "saving_throw")[1].dc, 13)
    local hero = H.view("hero")
    t.ok(conditions.has(hero, "strength_tests_disadvantage"), "Disadvantage on Strength tests")
    t.eq(hero.conditions.damage_reduction.instances[1].damage_penalty, { count = 1, sides = 4 }, "minus 1d4 damage")
    t.eq(hero.conditions.strength_tests_disadvantage.instances[1].save, { ability = "str", dc = 13, at = "turn_end" },
        "the Strength save is repeated at the end of each of its turns")
end)

H.test("Gold Dragon Wyrmling: Weakening Breath, a successful Strength save gives no condition", function()
    MK.fight("gold_dragon_wyrmling", { hero_at = { 7, 5 } })
    H.rig({ { 19 } })
    rules.apply("m", area_option("weakening_breath", "hero"))
    t.ok(not conditions.has(H.view("hero"), "strength_tests_disadvantage"), "no Disadvantage")
    t.ok(not conditions.has(H.view("hero"), "damage_reduction"), "no damage reduction")
end)

H.test("Ghost: Horrific Visage skips an Undead hero: no damage and no Frightened", function()
    MK.fight("ghost", { hero_at = { 7, 5 } })
    local hero = H.view("hero")
    hero.stats.creature_type = "undead"
    state.put(hero, "stats")
    local hp = H.view("hero").health.hp
    H.rig({ { 3, 4 } })
    rules.apply("m", area_option("horrific_visage", "hero"))
    t.eq(H.view("hero").health.hp, hp, "no damage")
    t.ok(not conditions.has(H.view("hero"), "frightened"), "not Frightened")
end)

H.test("PENDING R1 Ghost: Horrific Visage, a success grants 24-hour immunity (no per-creature immunity "
    .. "state)", function() end)

H.test("Lamia: Corrupting Touch, a failed Wisdom save (DC 13) leaves the hero Charmed and Poisoned for 1 hour", function()
    MK.fight("lamia")
    local turn = H.view("m").res.turn_count
    H.rig({ { 2 }, { 1, 1, 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "corrupting_touch", target = "hero" })
    t.eq(H.named(events, "saving_throw")[1].dc, 13)
    t.ok(conditions.has(H.view("hero"), "charmed"), "charmed")
    t.ok(conditions.has(H.view("hero"), "poisoned"), "poisoned")
    t.eq(H.view("hero").conditions.poisoned.instances[1].ends.turn, turn + 600, "ten rounds a minute: 600 rounds")
end)

H.test("Minotaur of Baphomet: Gore after a straight 10-ft move adds 3d6 Piercing and Prone (Large or smaller)", function()
    charge("minotaur_of_baphomet", 3, 5, 7)
    H.rig({ { 19 }, { 1, 1, 1, 1 }, { 1, 1, 1 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "gore", target = "hero", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].hit, true)
    t.eq(H.view("hero").health.hp, 500 - 11, "4d6+4 and 3d6")
    t.ok(conditions.has(H.view("hero"), "prone"), "prone")
end)

H.test("Minotaur of Baphomet: Gore without a move adds no 3d6 and no Prone", function()
    charge("minotaur_of_baphomet", 5, 5, 7)
    H.rig({ { 19 }, { 1, 1, 1, 1 } })
    rules.apply("m", { kind = "attack", attack = "gore", target = "hero", mode = "melee" })
    t.eq(H.view("hero").health.hp, 500 - 8, "4d6+4 only")
    t.ok(not conditions.has(H.view("hero"), "prone"), "not prone")
end)

H.test("Wereboar: Tusk after a straight 20-ft move adds 2d6 Piercing and Prone (Medium or smaller)", function()
    charge("wereboar", 1, 6, 7)
    H.rig({ { 19 }, { 1, 1 }, { 1, 1 } })
    rules.apply("m", { kind = "attack", attack = "tusk", target = "hero", mode = "melee" })
    t.eq(H.view("hero").health.hp, 500 - 7, "2d6+3 and 2d6")
    t.ok(conditions.has(H.view("hero"), "prone"), "prone")
end)

H.test("Elephant: Gore after a straight 20-ft move knocks a Huge or smaller hero Prone", function()
    charge("elephant", 1, 7, 10)
    H.rig({ { 19 }, { 1, 1 } })
    rules.apply("m", { kind = "attack", attack = "gore", target = "hero", mode = "melee" })
    t.eq(H.view("hero").health.hp, 500 - 8, "2d8+6")
    t.ok(conditions.has(H.view("hero"), "prone"), "prone")
end)

H.test("Swarm of Crawling Claws: 2d8+2 Necrotic while the swarm is Bloodied", function()
    MK.fight("swarm_of_crawling_claws")
    H.patch("m", "health", { hp = 24, max = 49 })
    H.rig({ { 19 }, { 8, 8 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "swarm_of_grasping_hands", target = "hero", mode = "melee" })
    t.eq(H.named(events, "damage")[1].total, 18)
end)

H.test("Swarm of Crawling Claws: 4d8+2 Necrotic while the swarm is not Bloodied", function()
    MK.fight("swarm_of_crawling_claws")
    H.rig({ { 19 }, { 8, 8, 8, 8 } })
    local _, events = rules.apply("m", { kind = "attack", attack = "swarm_of_grasping_hands", target = "hero", mode = "melee" })
    t.eq(H.named(events, "damage")[1].total, 34)
end)

H.test("Tough Boss: a Warhammer hit pushes a Medium hero 10 ft straight away", function()
    MK.fight("tough_boss")
    H.rig({ { 19 }, { 1, 1 } })
    rules.apply("m", { kind = "attack", attack = "warhammer", target = "hero", mode = "melee" })
    t.eq(H.view("hero").pos.col, 2, "pushed from column 4 to column 2")
    t.eq(H.view("hero").pos.row, 5, "same row")
end)

H.test("Ettin: a Morningstar hit gives the hero Disadvantage on its next attack before its next turn ends", function()
    MK.fight("ettin")
    H.rig({ { 19 }, { 1, 1 } })
    rules.apply("m", { kind = "attack", attack = "morningstar", target = "hero", mode = "melee" })
    t.ok(conditions.has(H.view("hero"), "disadvantage_next_attack"), "marked")
    H.activate("hero")
    H.rig({ { 17, 3 } })
    local _, events = rules.apply("hero", { kind = "attack", attack = melee_entry(H.view("hero")).id, target = "m", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "disadvantage")
    t.ok(not conditions.has(H.view("hero"), "disadvantage_next_attack"), "used up")
end)

---------------------------------------------------------------- PENDING: needs core or data (requests-cr_3_4.md)
-- Each stands for an effect test and a limit test of a stat-block action or trait that the core does not run yet.

H.test("PENDING R1 Basilisk: Petrifying Gaze, 30-ft cone, CON DC 12, Restrained then Petrified; recharge "
    .. "4-6 (a Bonus Action with Recharge: not run by the core)", function() end)
H.test("PENDING R1 Minotaur of Baphomet: Gore recharge 5-6 limit (an attack's Recharge is not enforced)", function() end)
H.test("PENDING R2 Green Hag: Coven Magic needs two hag allies (a trait with no fight effect yet)", function() end)
H.test("PENDING R2 Doppelganger: Read Thoughts casts Detect Thoughts (CHA DC 12): no spell data for Detect Thoughts",
    function() end)
H.test("PENDING R2 Ghost: Etherealness at will: spell data exists but no effect code (rules/spells) yet", function() end)
H.test("PENDING R2 Lamia: Geas, Major Image, Scrying, Disguise Self, Minor Illusion have no spell data (missing)",
    function() end)
H.test("PENDING R3 Bugbear Stalker: Quick Grapple, DEX DC 13 within 10 ft, Grappled (escape DC 13): a Bonus Action "
    .. "save (R3)", function() end)
H.test("PENDING R3 Incubus: Nightmare, recharge 6, WIS DC 15 within 60 ft; Unconscious or 4d8 Psychic", function() end)
H.test("PENDING R3 Lamia: Leap up to 30 ft for 10 ft of movement", function() end)
H.test("PENDING R3 Elephant: Trample, DEX DC 16 on a Prone target within 5 ft, 2d10+6, half", function() end)
H.test("PENDING R3 Couatl: Divine Aid 2/Day casts Bless, Lesser Restoration or Sanctuary", function() end)
H.test("PENDING R4 Chuul: Paralyzing Tentacles, CON DC 13 on a grappled creature, repeat save each "
    .. "turn", function() end)
H.test("PENDING R4 Mummy: Rotting Fist curse, no HP regain, maximum HP falls 3d6 a day, dust at 0 HP", function() end)
H.test("PENDING R4 Wereboar: Gore curse on a Humanoid, CON DC 12; cursed at 0 HP becomes a Wereboar", function() end)
H.test("PENDING R4 Weretiger: Bite curse on a Humanoid, CON DC 13", function() end)
H.test("PENDING R4 Werewolf: Bite curse on a Humanoid, CON DC 12", function() end)
H.test("PENDING R4 Incubus: Restless Touch curse for 24 hours, no benefit from Short Rests", function() end)
H.test("PENDING R4 Vampire Familiar: Umbral Dagger at 0 HP: Stable, Poisoned 1 hour, Paralyzed while "
    .. "Poisoned", function() end)
H.test("PENDING R4 Phase Spider: Bite at 0 HP: Stable, Poisoned 1 hour, Paralyzed while Poisoned", function() end)
H.test("PENDING R4 Ghost: Possession, recharge 6, CHA DC 13; the ghost controls the body", function() end)
H.test("PENDING R4 Succubus: Draining Kiss, CON DC 15 on a Charmed creature; maximum HP falls on a success "
    .. "too", function() end)
H.test("PENDING R4 Wight: Life Drain, a slain Humanoid rises as a Zombie after 24 hours (twelve at "
    .. "most)", function() end)
H.test("PENDING R5 Doppelganger: Shape-Shift to a Medium or Small Humanoid (Bonus Action)", function() end)
H.test("PENDING R5 Wereboar: Shape-Shift; Gore only in boar or hybrid form, Javelin and Bite only as Humanoid or "
    .. "hybrid", function() end)
H.test("PENDING R5 Weretiger: Shape-Shift; Prowl (Tiger or hybrid, Bonus Action, then Hide); Bite only in tiger "
    .. "form", function() end)
H.test("PENDING R5 Werewolf: Shape-Shift to a Large wolf-humanoid or a Medium wolf", function() end)
H.test("PENDING R5 Incubus: Succubus Form after a Long Rest, using that stat block", function() end)
H.test("PENDING R5 Succubus: Incubus Form after a Long Rest; Shape-Shift keeps the stat block", function() end)
H.test("PENDING R7 Doppelganger: Slam has Advantage in the first round of each combat", function() end)
H.test("PENDING R7 Bugbear Stalker: Morningstar has Advantage on a creature the bugbear grapples", function() end)
H.test("PENDING R9 Nightmare: Ethereal Stride, a willing creature within 5 ft moves to the Ethereal "
    .. "Plane", function() end)
H.test("PENDING R9 Phase Spider: Ethereal Jaunt (Bonus Action) and Ethereal Sight 60 ft", function() end)
H.test("PENDING R9 Ghost: Incorporeal Movement through creatures; 5 (1d10) Force if it ends inside an "
    .. "object", function() end)
H.test("PENDING R9 Swarm of Crawling Claws: Swarm occupies another creature's space and passes Tiny "
    .. "openings", function() end)
H.test("PENDING R9 Phase Spider: Web Walker ignores webs and knows where webbed creatures are", function() end)
H.test("PENDING R9 Bugbear Stalker: Abduct needs no extra movement to move a creature it grapples", function() end)
H.test("PENDING R9 Black Pudding: Amorphous moves through a 1-inch space", function() end)
H.test("PENDING R10 Black Pudding: Split into two puddings when Bloodied, or hit by Lightning or Slashing (10+ "
    .. "HP): a Reaction trigger the core does not offer (reaction_offers has no damage trigger)", function() end)
H.test("PENDING R10 Black Pudding: Corrosive Form destroys nonmagical ammunition and gives a weapon -1 per "
    .. "hit", function() end)
H.test("PENDING R10 Black Pudding: Dissolving Pseudopod gives worn armour a -1 AC penalty, destroyed at AC "
    .. "10", function() end)
H.test("PENDING R11 Bearded Devil: Infernal Glaive wound on a failed CON save DC 12: 1d10 each turn until "
    .. "healed (the rider's condition is not modelled)", function() end)
H.test("PENDING R11 Bearded Devil: no HP regain while Poisoned by the Beard", function() end)
H.test("PENDING R11 Swarm of Crawling Claws: can't regain Hit Points or gain Temporary Hit Points", function() end)
H.test("PENDING R12 Nightmare: Confer Fire Resistance grants Resistance to Fire to a rider", function() end)
H.test("PENDING R12 Nightmare: Illumination sheds Bright Light 10 ft and Dim Light 10 ft further", function() end)
H.test("PENDING R12 Vampire Familiar: Vampiric Connection lets the vampire perceive through the "
    .. "familiar", function() end)
