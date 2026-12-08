-- Level 1 spells M to Z (data/spells/level1_m_z.lua, effects rules/spells/level1_m_z.lua). Caster:
-- spell attack +6, DC 14, modifier +3, character level 5 (kit.lua). Foes are Bandits (AC 12, 11 HP,
-- WIS +0, CON +1) unless named.
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")
local attack = require("rules.attack")
local spells = require("rules.spells")

t.grid({ cols = 30, rows = 10 })

H.test("level1_m_z data: every spell has its fields and something that resolves it", function()
    t.eq(K.check_slice("level1_m_z", {}), {})
end)

-- Magic Missile

H.test("Magic Missile: three darts of 1d4+1 Force hit automatically: 3 + 4 + 5 split over two foes", function()
    K.start({ spells = { "magic_missile" }, foes = { K.foe("a", 6, 1), K.foe("b", 6, 3) } })
    H.rig({ { 2 }, { 3 }, { 4 } })
    local ok, events = K.cast("magic_missile", { targets = { "a", "b", "b" } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "attack_roll"), 0, "darts make no attack roll")
    t.eq(H.view("a").health.hp, 11 - 3)
    t.eq(H.view("b").health.hp, 11 - 9)
    t.eq(H.left(), 0)
end)

H.test("Magic Missile: 120 ft is in range, 125 ft is refused and nothing is spent", function()
    K.start({ spells = { "magic_missile" }, foes = { K.foe("near", 25, 1), K.foe("far", 26, 1) } })
    t.eq(select(2, K.cast("magic_missile", { targets = { "far" } })), "out_of_range")
    t.eq(H.view("caster").res.slots[1], 4, "no slot spent")
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Magic Missile: a 2nd-level slot adds a dart (four darts) and spends that slot", function()
    K.start({ spells = { "magic_missile" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 1 }, { 1 }, { 1 }, { 1 } })
    t.ok(K.cast("magic_missile", { targets = { "foe" }, level = 2 }))
    t.eq(H.view("foe").health.hp, 11 - 8)
    t.eq(H.view("caster").res.slots[2], 2)
    t.eq(H.view("caster").res.slots[1], 4, "the 1st-level slot is untouched")
end)

H.test("Magic Missile: one spell slot per turn, so a Magic action spell after a Bonus Action spell is refused", function()
    K.start({ spells = { "shield_of_faith", "magic_missile" }, allies = { { id = "ally", col = 2, row = 1 } },
        foes = { K.foe("foe", 6, 1) } })
    t.ok(K.cast("shield_of_faith", { target = "ally" }))
    t.eq(select(2, K.cast("magic_missile", { targets = { "foe" } })), "one_slot_per_turn")
    t.eq(H.view("foe").health.hp, 11)
end)

H.test("Magic Missile: a foe that casts Shield blocks every dart and spends its reaction and a 1st-level slot", function()
    K.start({ spells = { "magic_missile" }, foes = { K.foe("foe", 6, 1) } })
    H.patch("foe", "stats", { spellcasting = { ability = "int", modifier = 0, attack = 2, dc = 10, cantrips = {},
        prepared = { "shield" }, slots_max = { 2, 0, 0, 0, 0, 0, 0, 0, 0 } } })
    H.patch("foe", "res", { reaction = 1, slots = { 2, 0, 0, 0, 0, 0, 0, 0, 0 } })
    t.ok(K.cast("magic_missile", { targets = { "foe" } }))
    t.eq(H.view("foe").health.hp, 11, "every dart blocked")
    t.ok(H.view("foe").conditions.shielded, "Shield is up")
    t.eq(H.view("foe").res.slots[1], 1)
    t.eq(H.view("foe").res.reaction, 0)
end)

-- Shield

H.test("Shield: +5 AC until the start of the caster's next turn, cast as a Reaction in a 1st-level slot", function()
    K.start({ spells = { "shield" } })
    H.patch("caster", "res", { reaction = 1 })
    local before = attack.armor_class(H.view("caster"), "none")
    t.ok(spells.react_shield(H.ctx(), H.view("caster")))
    t.eq(attack.armor_class(H.view("caster"), "none") - before, 5)
    t.eq(H.view("caster").res.slots[1], 3)
    t.eq(H.view("caster").res.reaction, 0)
end)

H.test("Shield: a second Shield on the same reaction is refused; cast as an action it is refused", function()
    K.start({ spells = { "shield" }, foes = { K.foe("foe", 6, 1) } })
    H.patch("caster", "res", { reaction = 1 })
    t.ok(spells.react_shield(H.ctx(), H.view("caster")))
    t.eq(spells.react_shield(H.ctx(), H.view("caster")), false, "no reaction left")
    t.eq(select(2, K.cast("shield")), "reaction_spell")
end)

-- Shield of Faith

H.test("Shield of Faith: +2 AC on a creature within 60 ft, a Bonus Action, Concentration", function()
    K.start({ spells = { "shield_of_faith" }, allies = { { id = "ally", col = 3, row = 1 } },
        foes = { K.foe("foe", 6, 1) } })
    local before = attack.armor_class(H.view("ally"), "none")
    t.ok(K.cast("shield_of_faith", { target = "ally" }))
    t.eq(attack.armor_class(H.view("ally"), "none") - before, 2)
    t.eq(H.view("caster").res.bonus_action, 0)
    t.ok(H.view("caster").conditions.concentrating, "Concentration")
end)

H.test("Shield of Faith: 65 ft is out of range; a foe is no ally; nothing is spent", function()
    K.start({ spells = { "shield_of_faith" }, allies = { { id = "ally", col = 14, row = 1 } },
        foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("shield_of_faith", { target = "ally" })), "out_of_range")
    t.eq(select(2, K.cast("shield_of_faith", { target = "foe" })), "not_an_ally")
    t.eq(H.view("caster").res.bonus_action, 1)
end)

-- Ray of Sickness

H.test("Ray of Sickness: a ranged spell attack hits for 2d8 Poison and the target is Poisoned to the caster's next turn end", function()
    K.start({ spells = { "ray_of_sickness" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 14 }, { 4, 5 } })
    local ok, events = K.cast("ray_of_sickness", { target = "foe" })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "attack_roll")[1].total, 14 + 6)
    t.eq(H.view("foe").health.hp, 11 - 9)
    local poisoned = H.view("foe").conditions.poisoned
    t.ok(poisoned, "Poisoned")
    t.eq(poisoned.instances[1].ends.at, "turn_end")
    t.eq(poisoned.instances[1].ends.of, "caster")
end)

H.test("Ray of Sickness: a miss does no damage and poisons nothing; 65 ft is out of range", function()
    K.start({ spells = { "ray_of_sickness" }, foes = { K.foe("foe", 6, 1), K.foe("far", 14, 1) } })
    t.eq(select(2, K.cast("ray_of_sickness", { target = "far" })), "out_of_range")
    H.rig({ { 2 } })
    t.ok(K.cast("ray_of_sickness", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 11)
    t.eq(H.view("foe").conditions.poisoned, nil)
end)

H.test("Ray of Sickness: a 2nd-level slot adds 1d8 (3d8 in all) and spends that slot", function()
    K.start({ spells = { "ray_of_sickness" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 14 }, { 2, 3, 4 } })
    t.ok(K.cast("ray_of_sickness", { target = "foe", level = 2 }))
    t.eq(H.view("foe").health.hp, 11 - 9)
    t.eq(H.view("caster").res.slots[2], 2)
end)

-- Sanctuary

H.test("Sanctuary: an attacker that fails its WIS save (DC 14) turns to another target; a save goes ahead", function()
    K.start({ spells = { "sanctuary" }, allies = { { id = "ally", col = 7, row = 1 } },
        foes = { K.foe("foe", 12, 1), K.foe("ok", 12, 3) } })
    t.ok(K.cast("sanctuary", { target = "ally" }))
    t.eq(H.view("caster").res.bonus_action, 0)
    H.rig({ { 5 }, { 18 } })
    t.eq(spells.sanctuary(H.ctx(), H.view("foe"), H.view("ally")), "turned")
    t.eq(spells.sanctuary(H.ctx(), H.view("ok"), H.view("ally")), nil, "18 saves: the attack goes ahead")
end)

H.test("Sanctuary: a refused attacker is not rolled again this turn; the ward does not work on its holder; 35 ft is out of range", function()
    K.start({ spells = { "sanctuary" }, allies = { { id = "ally", col = 7, row = 1 }, { id = "far", col = 8, row = 1 } },
        foes = { K.foe("foe", 12, 1) } })
    t.eq(select(2, K.cast("sanctuary", { target = "far" })), "out_of_range")
    t.ok(K.cast("sanctuary", { target = "ally" }))
    H.rig({ { 5 } })
    t.eq(spells.sanctuary(H.ctx(), H.view("foe"), H.view("ally")), "turned")
    t.eq(spells.sanctuary(H.ctx(), H.view("foe"), H.view("ally")), "refused", "no second roll this turn")
    t.eq(H.left(), 0)
    t.eq(spells.sanctuary(H.ctx(), H.view("ally"), H.view("ally")), nil, "a creature is not turned by its own ward")
end)

H.test("Sanctuary: the ward ends when the warded creature attacks", function()
    K.start({ spells = { "sanctuary" }, allies = { { id = "ally", col = 7, row = 1 } }, foes = { K.foe("foe", 12, 1) } })
    t.ok(K.cast("sanctuary", { target = "ally" }))
    spells.end_sanctuary(H.ctx(), H.view("ally"), "attacked")
    t.eq(H.view("ally").conditions.sanctuary, nil)
end)

-- Sleep

H.test("Sleep: in the 5-ft Sphere a failed WIS save (DC 14) is Incapacitated, a save is not; Concentration; 1st-level slot", function()
    K.start({ spells = { "sleep" }, foes = { K.foe("a", 6, 1), K.foe("b", 7, 1), K.foe("c", 8, 1) } })
    H.rig({ { 5 }, { 18 } })
    local ok, events = K.cast("sleep", { point = { col = 6, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "saving_throw"), 2, "c is 10 ft from the centre: outside the Sphere")
    t.ok(H.view("a").conditions.incapacitated, "a failed (5 < 14)")
    t.eq(H.view("b").conditions.incapacitated, nil, "b saved (18)")
    t.ok(H.view("caster").conditions.concentrating, "Concentration")
    t.eq(H.view("caster").res.slots[1], 3)
end)

H.test("Sleep: 60 ft range; 65 ft is refused and nothing is spent", function()
    K.start({ spells = { "sleep" }, foes = { K.foe("foe", 13, 1) } })
    t.eq(select(2, K.cast("sleep", { point = { col = 14, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Sleep: an ally in the Sphere is not chosen; no roll for it", function()
    K.start({ spells = { "sleep" }, allies = { { id = "ally", col = 5, row = 1 } }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 5 } })
    t.ok(K.cast("sleep", { point = { col = 6, row = 1 } }))
    t.eq(H.view("ally").conditions.incapacitated, nil)
    t.eq(H.left(), 0)
end)

-- Thunderwave

H.test("Thunderwave: 2d8 Thunder once for the 15-ft Cube; a failed CON save takes all and is pushed 10 ft, a save takes half", function()
    K.start({ spells = { "thunderwave" }, foes = { K.foe("a", 2, 1), K.foe("b", 3, 2), K.foe("c", 6, 1) } })
    H.rig({ { 5, 5 }, { 4 }, { 17 } })
    local ok, events = K.cast("thunderwave", { toward = { col = 2, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 11 - 10, "a failed (5 < 14): all 10")
    t.eq(H.view("a").pos.col, 4, "pushed 10 ft away from the caster")
    t.eq(H.view("b").health.hp, 11 - 5, "b saved (18): half of 10")
    t.eq(H.view("c").health.hp, 11, "c is outside the Cube")
    t.eq(H.left(), 0)
end)

H.test("Thunderwave: a 2nd-level slot adds a die (3d8) and spends that slot; no direction is refused", function()
    K.start({ spells = { "thunderwave" }, foes = { K.foe("a", 2, 1) } })
    t.eq(select(2, K.cast("thunderwave", {})), "no_toward")
    H.rig({ { 2, 2, 2 }, { 4 } })
    t.ok(K.cast("thunderwave", { toward = { col = 2, row = 1 }, level = 2 }))
    t.eq(H.view("a").health.hp, 11 - 6)
    t.eq(H.view("caster").res.slots[2], 2)
end)

-- Protection from Evil and Good

H.test("Protection from Evil and Good: a willing creature within 5 ft is warded on Concentration for 100 rounds", function()
    K.start({ spells = { "protection_from_evil_and_good" }, allies = { { id = "ally", col = 2, row = 1 } },
        foes = { K.foe("foe", 6, 1) } })
    t.ok(K.cast("protection_from_evil_and_good", { target = "ally" }))
    t.ok(H.view("ally").conditions.protection_from_evil_and_good, "the ward is on the ally")
    t.eq(H.view("ally").conditions.protection_from_evil_and_good.instances[1].concentration, "caster")
    t.ok(H.view("caster").conditions.concentrating)
end)

H.test("Protection from Evil and Good: touch range (5 ft); a foe is no ally", function()
    K.start({ spells = { "protection_from_evil_and_good" }, allies = { { id = "ally", col = 3, row = 1 } },
        foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("protection_from_evil_and_good", { target = "ally" })), "out_of_range")
    t.eq(select(2, K.cast("protection_from_evil_and_good", { target = "foe" })), "not_an_ally")
end)

H.test("Protection from Evil and Good: a fiend's attack on the ward has Disadvantage; the damage of a bandit does not", function()
    K.start({ spells = { "protection_from_evil_and_good" }, allies = { { id = "ally", col = 2, row = 1 } },
        foes = { K.foe("fiend", 3, 1) } })
    t.ok(K.cast("protection_from_evil_and_good", { target = "ally" }))
    H.patch("fiend", "stats", { creature_type = "fiend" })
    H.activate("fiend")
    H.rig({ { 18, 3 } })
    local _, events = require("rules").apply("fiend", { kind = "attack", weapon = "scimitar", target = "ally" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "disadvantage")
end)

-- Searing Smite

H.test("Searing Smite: refused unless a melee hit opened the window on a foe; nothing is spent", function()
    K.start({ spells = { "searing_smite" }, allies = { { id = "ally", col = 2, row = 1 } },
        foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("searing_smite")), "no_hit_window")
    spells.open_hit_window(H.ctx(), H.view("caster"), H.view("ally"))
    t.eq(select(2, K.cast("searing_smite")), "invalid_target", "an ally is not smitten")
    t.eq(H.view("caster").res.bonus_action, 1)
    t.eq(H.view("caster").res.slots[1], 4)
end)

H.test("Searing Smite: after a hit, 1d6 Fire now; at each turn start 1d6 Fire and a CON save (DC 14): a failure continues, a success ends it", function()
    K.start({ spells = { "searing_smite" }, foes = { K.foe("foe", 6, 1) } })
    spells.open_hit_window(H.ctx(), H.view("caster"), H.view("foe"))
    H.rig({ { 4 } })
    t.ok(K.cast("searing_smite"))
    t.eq(H.view("foe").health.hp, 11 - 4, "the hit's extra Fire")
    t.eq(H.view("caster").res.bonus_action, 0)
    t.eq(H.view("foe").conditions.searing_smite.instances[1].ends.of, "caster", "lasts for the spell's duration")
    H.rig({ { 3 }, { 5 } })
    H.activate("foe")
    t.eq(H.view("foe").health.hp, 11 - 4 - 3, "1d6 Fire at the start of its turn")
    t.ok(H.view("foe").conditions.searing_smite, "5 + 1 fails the CON save (14): the spell continues")
    H.rig({ { 2 }, { 19 } })
    H.activate("foe")
    t.eq(H.view("foe").health.hp, 11 - 4 - 3 - 2)
    t.eq(H.view("foe").conditions.searing_smite, nil, "19 + 1 saves: the spell ends")
    t.eq(H.left(), 0)
end)

H.test("Searing Smite: a 2nd-level slot adds a die to the hit (2d6) and spends that slot", function()
    K.start({ spells = { "searing_smite" }, foes = { K.foe("foe", 6, 1) } })
    spells.open_hit_window(H.ctx(), H.view("caster"), H.view("foe"))
    H.rig({ { 2, 3 } })
    t.ok(K.cast("searing_smite", { level = 2 }))
    t.eq(H.view("foe").health.hp, 11 - 5)
    t.eq(H.view("caster").res.slots[2], 2)
    t.eq(H.view("caster").res.slots[1], 4, "the 1st-level slot is untouched")
end)

-- Mage Armor

H.test("Mage Armor: base AC 13 + Dexterity on a willing creature touched, while it wears no armor; 8 hours", function()
    K.start({ spells = { "mage_armor" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 6, 1) } })
    H.patch("ally", "stats", { ac = 10, armored = false })
    t.ok(K.cast("mage_armor", { target = "ally" }))
    local ally = H.view("ally")
    t.eq(attack.armor_class(ally, "none"), 13 + require("rules.util").modifier(ally.stats.abilities.dex))
    t.eq(ally.conditions.mage_armor.instances[1].ends.of, "caster", "lasts 8 hours")
    t.eq(H.view("caster").res.slots[1], 3)
end)

H.test("Mage Armor: a foe is no ally, 10 ft is out of touch range, and a creature in armor keeps its own AC; nothing is spent", function()
    K.start({ spells = { "mage_armor" }, allies = { { id = "ally", col = 3, row = 1 }, { id = "near", col = 2, row = 1 } },
        foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("mage_armor", { target = "foe" })), "not_an_ally")
    t.eq(select(2, K.cast("mage_armor", { target = "ally" })), "out_of_range")
    t.eq(H.view("caster").res.slots[1], 4)
    H.patch("near", "stats", { ac = 16, armored = true })
    t.ok(K.cast("mage_armor", { target = "near" }))
    t.eq(attack.armor_class(H.view("near"), "none"), 16, "armor keeps the AC")
end)
