-- The game's party sheets as combatants (rules/sheet.lua), and the Cleric and Ranger spells they
-- prepare at level 1 (SRD 5.2.1 pp. 107-169): Wren (hero-4), Tamsin (hero-5) and Maren (hero-6)
-- are Clerics, Kaelen (hero-3) a Ranger.
local H = require("rules.tests.helper")
local rules = require("rules")
local sheets = require("rules.tests.sheets")
local attack = require("rules.attack")
local saves = require("rules.saves")
local damage = require("rules.damage")
local sight = require("rules.sight")
local grid = require("rules.grid")
local state = require("rules.state")
local stats = require("rules.stats")

local function hero(id, col, row) return { sheet = sheets[id], col = col, row = row } end
local function monster(id, kind, col, row) return { id = id, kind = kind, col = col, row = row } end

local function start(heroes, monsters, active)
    H.start({ heroes = heroes, monsters = monsters })
    H.activate(active or heroes[1].sheet.id)
end

local function cast(id, fields)
    local action = { kind = "cast" }
    for key, value in pairs(fields) do action[key] = value end
    return rules.apply(id, action)
end

H.test("each party sheet becomes a combatant with the sheet's own numbers", function()
    for _, id in ipairs({ "hero-3", "hero-4", "hero-5", "hero-6" }) do
        local sheet = sheets[id]
        local built, reason = rules.combatant_from_sheet(sheet)
        t.ok(built ~= nil, id .. ": " .. tostring(reason))
        local s = built.stats
        t.eq(built.hp, sheet.hit_points.maximum, id .. " hp")
        t.eq(s.ac, sheet.armor_class.value, id .. " ac")
        t.eq(s.speed, sheet.speed_feet, id .. " speed")
        t.eq(s.size, sheet.size, id .. " size")
        t.eq(s.proficiency, sheet.proficiency_bonus, id .. " proficiency")
        t.eq(s.initiative, sheet.initiative_modifier.value, id .. " initiative")
        t.eq(s.abilities, sheet.ability_scores, id .. " abilities")
        t.eq(s.saves, sheet.saving_throws, id .. " saves")
        t.eq(s.skills, sheet.skills, id .. " skills")
        t.eq(s.level, 1)
        t.eq(s.name, sheet.name)
        for index, given in ipairs(sheet.attacks) do
            local entry = s.attacks[index]
            t.eq(entry.to_hit, given.attack_bonus, id .. " " .. given.id .. " to hit")
            t.eq(entry.damage_text, given.damage, id .. " " .. given.id .. " damage")
            t.eq(entry.damage_type, given.damage_type, id .. " " .. given.id .. " type")
        end
        t.eq(s.attacks[#s.attacks].id, "unarmed_strike")
        t.eq(s.spellcasting.attack, sheet.spellcasting.attack_bonus, id .. " spell attack")
        t.eq(s.spellcasting.dc, sheet.spellcasting.save_dc, id .. " spell DC")
        t.eq(s.spellcasting.slots_max, { 2 }, id .. " slots")
        t.eq(built.resources.slots, { 2 })
    end
end)

H.test("Kaelen: a level 1 Ranger with free Hunter's Marks and Magic Initiate cantrips", function()
    local s = rules.combatant_from_sheet(sheets["hero-3"]).stats
    t.eq(s.class, "ranger")
    t.eq(s.species, "human")
    t.eq(s.senses, {})
    t.eq(s.defenses.resistances, {})
    local longbow = stats.attack(s, "longbow")
    t.eq({ longbow.melee, longbow.ranged, longbow.range, longbow.heavy }, { false, true, { 150, 600 }, true })
    local dagger = stats.attack(s, "dagger")
    t.eq({ dagger.melee, dagger.ranged, dagger.thrown, dagger.range }, { true, true, true, { 20, 60 } })
    t.eq(stats.attack(s, "scimitar").mastery, nil, "Nick and Topple are for a Sickle and a Lance")
    t.eq(s.masteries, { "sickle", "lance" })
    local casting = s.spellcasting
    t.eq(casting.cantrips, { "resistance", "shillelagh" })
    t.eq(casting.prepared, { "hunters_mark", "fog_cloud", "animal_friendship" })
    t.eq(casting.by_spell.hunters_mark.free_use, "favored_enemy")
    t.eq({ casting.by_spell.resistance.ability, casting.by_spell.resistance.attack, casting.by_spell.resistance.dc },
        { "int", 1, 9 }, "Magic Initiate casts with Intelligence")
    t.eq(casting.not_in_battle, { "detect_poison_and_disease" })
    t.eq(s.sheet_features, { in_battle = { "favored_enemy", "resourceful", "spellcasting", "weapon_mastery" },
        not_in_battle = {} })
    local built = rules.combatant_from_sheet(sheets["hero-3"])
    t.eq(built.resources.uses.favored_enemy, { left = 2, max = 2, recharge = "long" })
    t.eq(built.resources.uses.magic_initiate_versatile, { left = 1, max = 1, recharge = "long" })
end)

H.test("Wren, Tamsin and Maren: Clerics with their species defenses and feat spells", function()
    local wren = rules.combatant_from_sheet(sheets["hero-4"]).stats
    t.eq({ wren.class, wren.species, wren.senses.darkvision }, { "cleric", "dwarf", 120 })
    t.eq(wren.defenses.resistances, { "poison" })
    t.eq(wren.save_advantage_against, { "poisoned" })
    t.eq(wren.spellcasting.cantrips, { "resistance", "spare_the_dying" })
    t.eq(wren.spellcasting.prepared, { "sanctuary", "guiding_bolt", "inflict_wounds", "cure_wounds" })
    t.eq(wren.spellcasting.by_spell.cure_wounds, { ability = "int", modifier = 1, attack = 3, dc = 11,
        free_use = "magic_initiate_background" })
    t.eq(wren.spellcasting.by_spell.spare_the_dying.ability, "wis", "the better of class and feat")
    t.eq(wren.spellcasting.not_in_battle, { "create_or_destroy_water", "light", "mending", "thaumaturgy" })
    t.eq(wren.sheet_features.in_battle, { "damage_resistance", "darkvision", "divine_order", "hit_point_bonus", "spellcasting",
        "stonecunning" })

    local tamsin = rules.combatant_from_sheet(sheets["hero-5"]).stats
    t.eq(tamsin.defenses.resistances, {})
    t.eq(tamsin.spellcasting.cantrips, { "spare_the_dying", "resistance", "guidance" })
    t.eq(tamsin.spellcasting.prepared, { "guiding_bolt", "bane", "sanctuary" })
    t.eq(tamsin.spellcasting.by_spell.sanctuary.dc, 11)
    t.eq(tamsin.spellcasting.by_spell.resistance.dc, 13)

    local maren = rules.combatant_from_sheet(sheets["hero-6"]).stats
    t.eq({ maren.species, maren.senses.darkvision }, { "tiefling", 60 })
    t.eq(maren.defenses.resistances, { "poison" }, "Abyssal legacy: Poison Spray and poison Resistance")
    t.eq(maren.save_advantage_against, {})
    t.eq(maren.spellcasting.cantrips, { "spare_the_dying", "resistance", "sacred_flame", "poison_spray" })
    t.eq(maren.spellcasting.prepared, { "command", "bane", "healing_word" })
end)

H.test("a malformed sheet is refused with the field it lacks", function()
    local broken = {}
    for key, value in pairs(sheets["hero-4"]) do broken[key] = value end
    broken.class = "Artificer"
    t.eq(select(2, rules.combatant_from_sheet(broken)), "sheet_class")
    broken.class = "Cleric"
    broken.armor_class = nil
    t.eq(select(2, rules.combatant_from_sheet(broken)), "sheet_armor_class")
    local ok, err = pcall(rules.begin, { heroes = { { sheet = broken, col = 1, row = 1 } },
        monsters = { monster("foe", "bandit", 5, 5) } })
    t.eq(ok, false)
    t.ok(tostring(err):find("sheet_armor_class", 1, true) ~= nil, tostring(err))
end)

H.test("rules.begin takes heroes as sheets: the sheet's id, name, Hit Points, slots and uses", function()
    start({ hero("hero-4", 2, 2) }, { monster("foe", "bandit", 6, 2) })
    local wren = H.view("hero-4")
    t.eq(wren.info.name, "Wren")
    t.eq(wren.info.kind, "cleric")
    t.eq(wren.info.player, true)
    t.eq(wren.health, { hp = 10, max = 10, temp = 0 })
    t.eq(wren.res.slots, { 2 })
    t.eq(wren.res.uses.magic_initiate_background, { left = 1, max = 1, recharge = "long" })
end)

H.test("Wren casts Guiding Bolt: +4 to hit, 4d6 Radiant, the next attack on the target has Advantage", function()
    start({ hero("hero-4", 1, 1), { id = "ally", col = 7, row = 1 } }, { monster("ogre", "ogre", 8, 1) })
    H.rig({ { 15 }, { 2, 3, 4, 5 } })
    local ok, events = cast("hero-4", { spell = "guiding_bolt", target = "ogre" })
    t.ok(ok, tostring(events))
    local roll = H.named(events, "attack_roll")[1]
    t.eq({ roll.bonus, roll.total, roll.hit }, { 4, 19, true })
    local part = H.named(events, "damage")[1].parts[1]
    t.eq({ part.dice, part.faces, part.type, part.total }, { "4d6", { 2, 3, 4, 5 }, "radiant", 14 })
    t.eq(H.view("ogre").health.hp, 68 - 14)
    t.eq(H.view("hero-4").res.slots, { 1 })
    t.eq((attack.reasons(H.ctx(), H.view("ally"), H.view("ogre"), { mode = "melee" })), { "guided" })
end)

H.test("Wren casts Cure Wounds with a slot, then free through Magic Initiate (Intelligence)", function()
    start({ hero("hero-4", 1, 1), { id = "ally", col = 2, row = 1 } }, { monster("foe", "bandit", 15, 15) })
    H.patch("ally", "health", { hp = 10 })
    H.rig({ { 3, 4 } })
    local ok, events = cast("hero-4", { spell = "cure_wounds", target = "ally" })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "healed")[1].modifier, 1)
    t.eq(H.view("ally").health.hp, 10 + 7 + 1)
    t.eq(H.view("hero-4").res.slots, { 1 }, "a slot spent")
    local turn = state.turn()
    turn.round = turn.round + 1
    state.set_turn(turn)
    H.activate("hero-4")
    t.ok(H.find(rules.legal_actions("hero-4"), { kind = "cast", spell = "cure_wounds", free = true }) ~= nil,
        "the free cast is offered")
    H.rig({ { 1, 1 } })
    ok, events = cast("hero-4", { spell = "cure_wounds", target = "ally", free = true })
    t.ok(ok, tostring(events))
    local cast_event = H.named(events, "spell_cast")[1]
    t.eq({ cast_event.free_use, cast_event.uses_left }, { "magic_initiate_background", 0 })
    t.eq(H.view("hero-4").res.slots, { 1 }, "no slot spent")
    t.eq(H.view("ally").health.hp, 18 + 3)
end)

H.test("Spare the Dying: a creature at 0 HP within 15 ft becomes Stable", function()
    start({ hero("hero-4", 1, 1), { id = "ally", col = 4, row = 1 }, { id = "far", col = 5, row = 3 } },
        { monster("foe", "bandit", 15, 15) })
    local _, reason = cast("hero-4", { spell = "spare_the_dying", target = "ally" })
    t.eq(reason, "not_dying")
    damage.apply(H.ctx(), H.view("ally"), { { type = "slashing", total = 31 } }, {})
    damage.apply(H.ctx(), H.view("far"), { { type = "slashing", total = 31 } }, {})
    _, reason = cast("hero-4", { spell = "spare_the_dying", target = "far" })
    t.eq(reason, "out_of_range")
    t.ok(cast("hero-4", { spell = "spare_the_dying", target = "ally" }))
    t.eq(H.view("ally").death, { successes = 0, failures = 0, stable = true })
    t.eq(H.view("hero-4").res.slots, { 2 })
end)

H.test("Sanctuary: an attacker that fails its Wisdom save must pick another target", function()
    start({ hero("hero-4", 2, 2), hero("hero-5", 2, 3) }, { monster("foe", "bandit", 3, 2) }, "hero-5")
    local ok, events = cast("hero-5", { spell = "sanctuary", target = "hero-4", free = true })
    t.ok(ok, tostring(events))
    t.eq(H.view("hero-5").res.bonus_action, 0)
    t.eq(H.view("hero-5").res.uses.magic_initiate_background.left, 0)
    H.activate("foe")
    H.rig({ { 5 } })
    ok, events = rules.apply("foe", { kind = "attack", weapon = "scimitar", target = "hero-4" })
    t.ok(ok, tostring(events))
    local save = H.named(events, "saving_throw")[1]
    t.eq({ save.ability, save.dc, save.success }, { "wis", 11, false })
    t.eq(#H.named(events, "attack_roll"), 0)
    t.eq(H.view("foe").res.action, 1, "nothing spent")
    local _, reason = rules.apply("foe", { kind = "attack", weapon = "scimitar", target = "hero-4" })
    t.eq(reason, "sanctuary")
    t.eq(H.find(rules.legal_actions("foe"), { kind = "attack", target = "hero-4" }), nil)
    H.rig({ { 2 } })
    t.ok(rules.apply("foe", { kind = "attack", weapon = "scimitar", target = "hero-5" }))
    H.activate("hero-4")
    H.rig({ { 2 } })
    rules.apply("hero-4", { kind = "attack", weapon = "mace", target = "foe" })
    t.eq(H.view("hero-4").conditions.sanctuary, nil, "an attack roll ends the ward")
end)

H.test("Bane: a failed Charisma save subtracts 1d4 from attack rolls and saves", function()
    start({ hero("hero-6", 2, 2) }, { monster("b1", "bandit", 3, 2), monster("b2", "bandit", 3, 3) })
    H.rig({ { 3 }, { 15 } })
    t.ok(cast("hero-6", { spell = "bane", targets = { "b1", "b2" } }))
    t.ok(H.view("b1").conditions.baned ~= nil, "b1 failed")
    t.eq(H.view("b2").conditions.baned, nil, "b2 saved")
    t.ok(H.view("hero-6").conditions.concentrating ~= nil, "Concentration")
    H.activate("b1")
    H.rig({ { 12 }, { 2 } })
    local _, events = rules.apply("b1", { kind = "attack", weapon = "scimitar", target = "hero-6" })
    local roll = H.named(events, "attack_roll")[1]
    t.eq({ roll.bane, roll.total, roll.hit }, { 2, 12 + 3 - 2, false })
    H.rig({ { 10 }, { 4 } })
    local save = saves.roll(H.ctx(), H.view("b1"), "con", 10)
    t.eq({ save.bane, save.total, save.success }, { 4, 10 + 1 - 4, false })
end)

local function command(word, foe_col)
    start({ hero("hero-6", 1, 1) }, { monster("foe", "bandit", foe_col, 1) })
    H.rig({ { 4 } })
    local ok, events = cast("hero-6", { spell = "command", target = "foe", command = word })
    t.ok(ok, tostring(events))
    t.eq(H.view("foe").conditions.commanded.instances[1].word, word)
    local _, ended = rules.end_turn("hero-6")
    return ended
end

H.test("Command: Grovel knocks the target Prone and ends its turn", function()
    local events = command("grovel", 3)
    t.eq(H.named(events, "command_followed")[1].word, "grovel")
    t.ok(H.view("foe").conditions.prone ~= nil, "Prone")
    t.eq(H.view("foe").conditions.commanded, nil)
    t.eq(state.turn().active, "hero-6", "the bandit's turn passed")
end)

H.test("Command: Halt costs the target its turn", function()
    command("halt", 3)
    t.eq(H.view("foe").pos, { col = 3, row = 1 })
    t.eq(state.turn().active, "hero-6")
end)

H.test("Command: Flee dashes away; Approach comes within 5 ft and ends the turn", function()
    command("flee", 3)
    t.ok(H.view("foe").pos.col >= 3 + 10, "fled with the Dash action")
    t.eq(state.turn().active, "hero-6")
    command("approach", 8)
    t.ok(grid.distance(H.view("foe"), H.view("hero-6")) <= 5, "came within 5 ft")
    t.eq(state.turn().active, "hero-6")
end)

H.test("Poison Spray: a +5 ranged spell attack for 1d12 Poison", function()
    start({ hero("hero-6", 1, 1) }, { monster("foe", "bandit", 6, 1) })
    H.rig({ { 15 }, { 7 } })
    local _, events = cast("hero-6", { spell = "poison_spray", target = "foe" })
    t.eq(H.named(events, "attack_roll")[1].bonus, 5)
    t.eq(H.view("foe").health.hp, 11 - 7)
end)

H.test("Resistance: the chosen damage type is reduced by 1d4, once per turn", function()
    start({ hero("hero-4", 1, 1), { id = "ally", col = 2, row = 1 } }, { monster("foe", "bandit", 15, 15) })
    local _, reason = cast("hero-4", { spell = "resistance", target = "ally" })
    t.eq(reason, "no_damage_type")
    t.ok(cast("hero-4", { spell = "resistance", target = "ally", damage_type = "slashing" }))
    t.ok(H.view("hero-4").conditions.concentrating ~= nil, "Concentration")
    H.rig({ { 3 } })
    local event = damage.apply(H.ctx(), H.view("ally"), { { type = "slashing", total = 8 } }, {})
    t.eq({ event.total, event.resistance_spell.reduced }, { 5, 3 })
    event = damage.apply(H.ctx(), H.view("ally"), { { type = "slashing", total = 8 } }, {})
    t.eq(event.total, 8, "once per turn")
    t.eq(H.left(), 0)
end)

H.test("Guidance: 1d4 on ability checks with the chosen skill (Tamsin casts it with Charisma)", function()
    start({ hero("hero-5", 1, 1), { id = "ally", col = 2, row = 1 } }, { monster("foe", "bandit", 15, 15) })
    t.ok(cast("hero-5", { spell = "guidance", target = "ally", skill = "acrobatics" }))
    H.rig({ { 8 }, { 2 } })
    local check = saves.check(H.ctx(), H.view("ally"), "dex", "acrobatics", 10)
    t.eq({ check.guidance, check.total }, { 2, 8 + 1 + 2 })
    H.rig({ { 8 } })
    t.eq(saves.check(H.ctx(), H.view("ally"), "dex", "stealth", 10).guidance, nil)
end)

H.test("Kaelen: a free Hunter's Mark adds 1d6 Force to his hits; the mark moves when its target drops", function()
    start({ hero("hero-3", 1, 1) }, { monster("ogre", "ogre", 8, 1), monster("b1", "bandit", 8, 6) })
    t.ok(H.find(rules.legal_actions("hero-3"), { kind = "cast", spell = "hunters_mark", target = "ogre", free = true })
        ~= nil, "the free cast is offered")
    local ok, events = cast("hero-3", { spell = "hunters_mark", target = "ogre", free = true })
    t.ok(ok, tostring(events))
    local kaelen = H.view("hero-3")
    t.eq({ kaelen.res.bonus_action, kaelen.res.uses.favored_enemy.left, kaelen.res.slots[1] }, { 0, 1, 2 })
    H.rig({ { 15 }, { 4 }, { 3 } })
    ok, events = rules.apply("hero-3", { kind = "attack", weapon = "longbow", target = "ogre" })
    t.ok(ok, tostring(events))
    local hit = H.named(events, "damage")[1]
    t.eq({ hit.parts[1].total, hit.parts[2].type, hit.parts[2].total, hit.total }, { 4 + 3, "force", 3, 10 })
    H.patch("ogre", "health", { hp = 0 })
    H.give("ogre", "dead")
    H.activate("hero-3")
    local option = H.find(rules.legal_actions("hero-3"), { kind = "move_mark", target = "b1" })
    t.ok(option ~= nil, "moving the mark is offered")
    t.ok(rules.apply("hero-3", option))
    t.eq(H.view("b1").conditions.hunters_mark.source, "hero-3")
end)

H.test("Fog Cloud: creatures in the Heavily Obscured sphere can't be seen", function()
    start({ hero("hero-3", 1, 1) }, { monster("foe", "bandit", 10, 10) })
    t.ok(sight.can_see(H.ctx(), H.view("hero-3"), H.view("foe")), "seen before")
    local ok, events = cast("hero-3", { spell = "fog_cloud", point = { col = 11, row = 11 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("hero-3").res.slots, { 1 })
    t.eq(sight.can_see(H.ctx(), H.view("hero-3"), H.view("foe")), false)
    local advantage, disadvantage = attack.reasons(H.ctx(), H.view("hero-3"), H.view("foe"),
        { mode = "ranged", range = { 150, 600 } })
    t.eq({ advantage, disadvantage }, { { "unseen_attacker" }, { "unseen_target" } }, "neither sees the other")
end)

H.test("Animal Friendship: a Beast is Charmed until the caster's side harms it; not a Humanoid", function()
    start({ hero("hero-3", 1, 1), { id = "ally", col = 1, row = 2 } },
        { monster("wolf", "wolf", 3, 1), monster("foe", "bandit", 3, 3) })
    local _, reason = cast("hero-3", { spell = "animal_friendship", target = "foe" })
    t.eq(reason, "wrong_creature_type")
    H.rig({ { 2 } })
    t.ok(cast("hero-3", { spell = "animal_friendship", target = "wolf" }))
    t.eq(H.view("wolf").conditions.charmed.source, "hero-3")
    local wolf = H.view("wolf")
    t.eq(select(2, attack.check(H.ctx(), wolf, stats.attack(wolf.stats, "bite"), H.view("hero-3"), "melee")), "charmed")
    damage.apply(H.ctx(), H.view("wolf"), { { type = "fire", total = 1 } }, { source = "foe" })
    t.ok(H.view("wolf").conditions.charmed ~= nil, "its own side's damage doesn't end it")
    damage.apply(H.ctx(), H.view("wolf"), { { type = "fire", total = 1 } }, { source = "ally" })
    t.eq(H.view("wolf").conditions.charmed, nil)
end)

H.test("Shillelagh needs a Club or Quarterstaff, which Kaelen doesn't carry", function()
    start({ hero("hero-3", 1, 1) }, { monster("foe", "bandit", 15, 15) })
    local _, reason = cast("hero-3", { spell = "shillelagh" })
    t.eq(reason, "no_spell_weapon")
    t.eq(H.find(rules.legal_actions("hero-3"), { kind = "cast", spell = "shillelagh" }), nil)
end)

H.test("the sheet Clerics' turns offer their spells to the tactics", function()
    start({ hero("hero-6", 1, 1), { id = "ally", col = 2, row = 1 } }, { monster("foe", "bandit", 2, 2) })
    H.patch("ally", "health", { hp = 5 })
    local list = rules.legal_actions("hero-6")
    for _, wanted in ipairs({
        { kind = "cast", spell = "sacred_flame", target = "foe" },
        { kind = "cast", spell = "poison_spray", target = "foe" },
        { kind = "cast", spell = "command", target = "foe", command = "halt" },
        { kind = "cast", spell = "bane", target = "foe" },
        { kind = "cast", spell = "healing_word", target = "ally", bonus_action = true },
        { kind = "cast", spell = "resistance", target = "ally" },
        { kind = "attack", weapon = "mace", target = "foe" },
    }) do
        t.ok(H.find(list, wanted) ~= nil, wanted.spell or wanted.weapon)
    end
end)

H.test("each party hero takes a full turn: its options, a spell or an attack, then the end of its turn", function()
    start({ hero("hero-3", 1, 1), hero("hero-4", 1, 2), hero("hero-5", 1, 3), hero("hero-6", 1, 4) },
        { monster("b1", "bandit", 2, 2), monster("b2", "bandit", 6, 3) }, "hero-3")
    H.patch("hero-4", "health", { hp = 5 })
    for _, id in ipairs({ "hero-3", "hero-4", "hero-5", "hero-6" }) do
        H.activate(id)
        H.constant(10)
        local list = rules.legal_actions(id)
        local cast_option, attack_option = nil, nil
        for _, option in ipairs(list) do
            if option.kind == "cast" and not cast_option then cast_option = option end
            if option.kind == "attack" and not attack_option then attack_option = option end
        end
        t.ok(cast_option ~= nil, id .. " is offered a spell")
        t.ok(attack_option ~= nil or id == "hero-6", id .. " is offered an attack")
        local ok, reason = rules.apply(id, cast_option)
        t.ok(ok, id .. " casts " .. cast_option.spell .. ": " .. tostring(reason))
        t.ok(#rules.legal_actions(id) > 0, id .. " still has options")
        ok, reason = rules.end_turn(id)
        t.ok(ok, id .. " ends its turn: " .. tostring(reason))
        H.restore()
    end
end)

H.test("each party hero takes full turns through the live turn loop (turns.tick) with no error or refusal", function()
    local turns = require("turns")
    local logged = {}
    local real_log = host.log
    host.log = function(name, fields)
        logged[#logged + 1] = { name = name, fields = fields }
        return real_log(name, fields)
    end
    local ok, err = pcall(function()
        turns.start({ heroes = { hero("hero-3", 2, 2), hero("hero-4", 2, 3), hero("hero-5", 2, 4), hero("hero-6", 2, 5) },
            monsters = { monster("b1", "bandit", 8, 3), monster("b2", "bandit", 9, 4), monster("o1", "ogre", 12, 4) } })
        for _ = 1, 600 do
            if turns.tick() == "ended" then break end
            if state.turn().round > 3 then break end
        end
    end)
    host.log = real_log
    t.ok(ok, tostring(err))
    local ended, refused = {}, {}
    for _, entry in ipairs(logged) do
        -- The turn loop logs turn_end { id, why }; the rules' own turn_end event has no id.
        if entry.name == "turn_end" and entry.fields.why then ended[entry.fields.id] = true end
        if entry.name == "action_refused" then
            refused[#refused + 1] = entry.fields.id .. " " .. entry.fields.kind .. " " .. entry.fields.reason
        end
    end
    for _, id in ipairs({ "hero-3", "hero-4", "hero-5", "hero-6" }) do t.ok(ended[id], id .. " ended a turn") end
    t.eq(refused, {})
end)

H.test("a sheet's species traits reach Stats.features when a module defines them", function()
    local built = assert(rules.combatant_from_sheet(sheets["hero-4"]))
    for _, id in ipairs({ "damage_resistance", "darkvision", "hit_point_bonus", "stonecunning" }) do
        t.eq(built.stats.features[id], true, id)
    end
    t.eq(assert(rules.combatant_from_sheet(sheets["hero-3"])).stats.features.resourceful, true)
end)

H.test("a sheet's feature choices are the features' parameters", function()
    local sheet = require("rules.util").copy(sheets["hero-4"])
    sheet.class_features.primal_order = "Warden."
    sheet.species_traits.draconic_ancestry = "Red dragon."
    sheet.feature_choices = { primal_order = { order = "warden" }, draconic_ancestry = { ancestry = "red" } }
    local built = assert(rules.combatant_from_sheet(sheet))
    t.eq(built.stats.features.primal_order, { order = "warden" })
    t.eq(built.stats.features.draconic_ancestry, { ancestry = "red" })
    t.eq(built.stats.features.darkvision, true, "no choice: true")
end)

H.test("Pact Magic: a Warlock sheet's slots are a short-rest pool; a cast spends it at the pact level", function()
    local warlock = require("rules.util").copy(sheets["hero-4"])
    warlock.class = "Warlock"
    local built = assert(rules.combatant_from_sheet(warlock))
    t.eq(built.stats.spellcasting.pact, { count = 2, level = 1 })
    t.eq(built.resources.slots, {})
    t.eq(built.resources.uses.pact_magic, { left = 2, max = 2, recharge = "short" })
    H.start({ heroes = { { sheet = warlock, col = 1, row = 1 } }, monsters = { monster("ogre", "ogre", 8, 1) } })
    H.activate("hero-4")
    H.rig({ { 15 }, { 2, 3, 4, 5 } })
    local ok, events = cast("hero-4", { spell = "guiding_bolt", target = "ogre" })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "spell_cast")[1].free_use, "pact_magic")
    t.eq(H.view("hero-4").res.uses.pact_magic.left, 1)
    local _, reason = cast("hero-4", { spell = "guiding_bolt", target = "ogre" })
    t.ok(reason == "one_slot_per_turn" or reason == "no_action", tostring(reason))
end)

H.test("Pact Magic: a level 3 Warlock's pact slots are 2 of level 2", function()
    t.eq(stats.pact_slots("warlock", 3), { count = 2, level = 2 })
    t.eq(stats.pact_slots("wizard", 3), nil)
end)

H.test("worn armor and a Shield come from the sheet's equipment lines (data/armor.lua)", function()
    local function worn(id)
        local built = assert(rules.combatant_from_sheet(sheets[id]))
        return { built.stats.armor, built.stats.shield }
    end
    t.eq(worn("hero-3"), { "light", false }, "Studded Leather Armor")
    t.eq(worn("hero-4"), { "medium", true }, "Chain Shirt and Shield")
end)
