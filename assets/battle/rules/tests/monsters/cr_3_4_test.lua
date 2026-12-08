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

---------------------------------------------------------------- PENDING: needs core (requests-cr_3_4.md)
-- Each stands for an effect test and a limit test of a stat-block action or trait that the core does not run yet.

H.test("PENDING R1 Blue Dragon Wyrmling: Lightning Breath, 30-ft line, DEX DC 12, 6d6 Lightning, half; recharge "
    .. "5-6", function() end)
H.test("PENDING R1 Gold Dragon Wyrmling: Fire Breath, 15-ft cone, DEX DC 13, 4d10 Fire, half; recharge "
    .. "5-6", function() end)
H.test("PENDING R1 Gold Dragon Wyrmling: Weakening Breath, 15-ft cone, STR DC 13, -2 damage, repeat "
    .. "save", function() end)
H.test("PENDING R1 Red Dragon Wyrmling: Fire Breath, 15-ft cone, DEX DC 13, 7d6 Fire, half; recharge "
    .. "5-6", function() end)
H.test("PENDING R1 Hell Hound: Fire Breath, 15-ft cone, DEX DC 12, 5d6 Fire, half; recharge 5-6", function() end)
H.test("PENDING R1 Winter Wolf: Cold Breath, 15-ft cone, CON DC 12, 4d8 Cold, half; recharge 5-6", function() end)
H.test("PENDING R1 Basilisk: Petrifying Gaze, 30-ft cone, CON DC 12, Restrained then Petrified; recharge "
    .. "4-6", function() end)
H.test("PENDING R1 Ghost: Horrific Visage, 60-ft cone, WIS DC 13, 2d6+3 Psychic, Frightened, 24-hour "
    .. "immunity", function() end)
H.test("PENDING R1 Doppelganger: Unsettling Visage, 15-ft emanation, WIS DC 12, Frightened; recharge 6", function() end)
H.test("PENDING R1 Mummy: Dreadful Glare, 60 ft, WIS DC 11, Frightened until the end of its next turn", function() end)
H.test("PENDING R1 Minotaur of Baphomet: Gore recharge 5-6 limit", function() end)
H.test("PENDING R2 Couatl: spellcasting (WIS DC 15, at will and 1/Day each); Divine Aid 2/Day", function() end)
H.test("PENDING R2 Green Hag: spellcasting (WIS DC 12, +4 spell attack); Coven Magic needs two hag "
    .. "allies", function() end)
H.test("PENDING R2 Incubus: spellcasting (CHA DC 15); Dream and Hypnotic Pattern 1/Day each", function() end)
H.test("PENDING R2 Lamia: spellcasting (CHA DC 13); Geas, Major Image, Scrying 1/Day each", function() end)
H.test("PENDING R2 Doppelganger: Read Thoughts casts Detect Thoughts (CHA DC 12)", function() end)
H.test("PENDING R2 Ghost: Etherealness at will", function() end)
H.test("PENDING R2 Succubus: Charm casts Dominate Person (level 8, CHA DC 15) on a target", function() end)
H.test("PENDING R3 Bugbear Stalker: Quick Grapple, DEX DC 13 within 10 ft, Grappled (escape DC 13)", function() end)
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
H.test("PENDING R4 Lamia: Corrupting Touch curse for 1 hour, Charmed and Poisoned", function() end)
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
H.test("PENDING R6 Minotaur of Baphomet: Gore after a 10-ft straight move: 3d6 Piercing and Prone (Large or "
    .. "smaller)", function() end)
H.test("PENDING R6 Wereboar: Tusk after a 20-ft straight move: 2d6 Piercing and Prone (Medium or "
    .. "smaller)", function() end)
H.test("PENDING R6 Elephant: Gore after a 20-ft straight move: Prone (Huge or smaller)", function() end)
H.test("PENDING R7 Doppelganger: Slam has Advantage in the first round of each combat", function() end)
H.test("PENDING R7 Bugbear Stalker: Morningstar has Advantage on a creature the bugbear grapples", function() end)
H.test("PENDING R7 Swarm of Crawling Claws: 2d8+2 Necrotic while Bloodied, not 4d8+2", function() end)
H.test("PENDING R8 Tough Boss: Warhammer pushes a Large or smaller target 10 ft straight away", function() end)
H.test("PENDING R8 Ettin: Morningstar gives the target Disadvantage on its next attack before its next turn "
    .. "ends", function() end)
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
    .. "HP)", function() end)
H.test("PENDING R10 Black Pudding: Corrosive Form destroys nonmagical ammunition and gives a weapon -1 per "
    .. "hit", function() end)
H.test("PENDING R10 Black Pudding: Dissolving Pseudopod gives worn armour a -1 AC penalty, destroyed at AC "
    .. "10", function() end)
H.test("PENDING R11 Bearded Devil: Infernal Glaive wound on a failed CON save DC 12: 1d10 each turn until "
    .. "healed", function() end)
H.test("PENDING R11 Bearded Devil: Beard poisons until the start of the devil's next turn; no HP regain while "
    .. "poisoned", function() end)
H.test("PENDING R11 Swarm of Crawling Claws: can't regain Hit Points or gain Temporary Hit Points", function() end)
H.test("PENDING R12 Nightmare: Confer Fire Resistance grants Resistance to Fire to a rider", function() end)
H.test("PENDING R12 Nightmare: Illumination sheds Bright Light 10 ft and Dim Light 10 ft further", function() end)
H.test("PENDING R12 Vampire Familiar: Vampiric Connection lets the vampire perceive through the "
    .. "familiar", function() end)
