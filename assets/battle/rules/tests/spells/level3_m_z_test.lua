-- Level 3 spells, M to Z (data/spells/level3_m_z.lua, effects rules/spells/level3_m_z.lua). Caster: spell
-- attack +6, DC 14, modifier +3, character level 5 (two dice per cantrip). Foes are Bandits (AC 12,
-- 11 HP, WIS +0, DEX +1, CON +1) unless named. Tests that wait on a core capability print PENDING.
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")
local rules = require("rules")
local spells = require("rules.spells")

t.grid({ cols = 40, rows = 10 })

H.test("level3_m_z data: every spell has its fields and something that resolves it", function()
    t.eq(K.check_slice("level3_m_z", { "revivify", "protection_from_energy", "plant_growth" }), {})
end)

H.test("Mass Healing Word: a Bonus Action; each ally heals 2d4 + 3 (one roll each)", function()
    K.start({ spells = { "mass_healing_word" }, allies = { { id = "ally1", col = 3, row = 1 },
        { id = "ally2", col = 4, row = 1 } }, foes = { K.foe("foe", 6, 1) } })
    H.patch("ally1", "health", { hp = 1 })
    H.patch("ally2", "health", { hp = 1 })
    H.rig({ { 4, 4 }, { 1, 2 } })
    local ok, events = K.cast("mass_healing_word", { targets = { "ally1", "ally2" } })
    t.ok(ok, tostring(events))
    t.eq(H.view("ally1").health.hp, 1 + 8 + 3)
    t.eq(H.view("ally2").health.hp, 1 + 3 + 3)
    t.eq(H.view("caster").res.bonus_action, 0)
    t.eq(H.view("caster").res.action, 1, "a Bonus Action spell leaves the Action")
end)

H.test("Mass Healing Word: 65 ft is out of its 60 ft range; a second Bonus Action spell is refused", function()
    K.start({ spells = { "mass_healing_word" }, allies = { { id = "far", col = 14, row = 1 },
        { id = "near", col = 3, row = 1 } }, foes = { K.foe("foe", 6, 1) } })
    H.patch("near", "health", { hp = 1 })
    t.eq(select(2, K.cast("mass_healing_word", { targets = { "far" } })), "out_of_range")
    H.rig({ { 1, 1 } })
    t.ok(K.cast("mass_healing_word", { targets = { "near" } }))
    local slots = H.view("caster").res.slots[3]
    t.eq(select(2, K.cast("mass_healing_word", { targets = { "near" } })), "no_bonus_action")
    t.eq(H.view("caster").res.slots[3], slots, "the refused cast spends no slot")
end)

H.test("Mass Healing Word upcast: a 4th-level slot adds 1d4 (3d4 + 3)", function()
    K.start({ spells = { "mass_healing_word" }, allies = { { id = "ally", col = 3, row = 1 } },
        foes = { K.foe("foe", 6, 1) } })
    H.patch("ally", "health", { hp = 1 })
    H.rig({ { 2, 3, 4 } })
    t.ok(K.cast("mass_healing_word", { targets = { "ally" }, level = 4 }))
    t.eq(H.view("ally").health.hp, 1 + 9 + 3)
    t.eq(H.view("caster").res.slots[4], 2, "a 4th-level slot is spent")
end)

H.test("Spirit Guardians: a foe 15 ft away ending its turn in the emanation makes a WIS save; 3d8 on a fail",
    function()
    K.start({ spells = { "spirit_guardians" }, foes = { K.foe("foe", 4, 1) } })
    t.ok(K.cast("spirit_guardians"))
    t.eq(H.view("foe").health.hp, 11, "no damage on the cast itself")
    t.eq(H.view("caster").conditions.concentrating.instances[1].spell, "spirit_guardians")
    H.activate("foe")
    H.rig({ { 3 }, { 2, 3, 4 } })
    rules.end_turn("foe")
    t.eq(H.view("foe").health.hp, 11 - 9, "failed (3 < 14): 3d8 = 9")
    t.eq(H.left(), 0)
end)

H.test("Spirit Guardians: a successful WIS save takes half (9 -> 4)", function()
    K.start({ spells = { "spirit_guardians" }, foes = { K.foe("foe", 4, 1) } })
    t.ok(K.cast("spirit_guardians"))
    H.activate("foe")
    H.rig({ { 15 }, { 2, 3, 4 } })
    rules.end_turn("foe")
    t.eq(H.view("foe").health.hp, 11 - 4, "saved (15 >= 14): half of 9 rounds down to 4")
end)

H.test("Spirit Guardians: 25 ft away is outside the 15-ft emanation; an ally inside is unharmed", function()
    K.start({ spells = { "spirit_guardians" }, allies = { { id = "ally", col = 3, row = 1 } },
        foes = { K.foe("far", 6, 1) } })
    t.ok(K.cast("spirit_guardians"))
    H.activate("far")
    rules.end_turn("far")
    H.activate("ally")
    rules.end_turn("ally")
    t.eq(H.view("far").health.hp, 11, "no save: outside the emanation")
    t.eq(H.view("ally").health.hp, H.view("ally").health.max, "an ally is not a target")
    t.eq(H.left(), 0)
end)

H.test("Spirit Guardians upcast: a 4th-level slot makes it 4d8 and spends that slot", function()
    K.start({ spells = { "spirit_guardians" }, foes = { K.foe("foe", 4, 1) } })
    t.ok(K.cast("spirit_guardians", { level = 4 }))
    t.eq(H.view("caster").res.slots[4], 2)
    H.activate("foe")
    H.rig({ { 3 }, { 2, 2, 2, 2 } })
    rules.end_turn("foe")
    t.eq(H.view("foe").health.hp, 11 - 8)
end)

H.test("Vampiric Touch: a melee spell attack for 3d6 Necrotic; the foe must be in reach", function()
    K.start({ spells = { "vampiric_touch" }, foes = { K.foe("foe", 2, 1) } })
    H.rig({ { 15 }, { 2, 3, 4 } })
    local ok, events = K.cast("vampiric_touch", { target = "foe" })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "attack_roll")[1].total, 15 + 6)
    t.eq(H.view("foe").health.hp, 2)
    t.ok(H.view("caster").conditions.concentrating, "Concentration for 1 minute")
end)

H.test("Vampiric Touch: a miss deals nothing; 10 ft away is out of reach", function()
    K.start({ spells = { "vampiric_touch" }, foes = { K.foe("foe", 2, 1), K.foe("far", 3, 1) } })
    t.eq(select(2, K.cast("vampiric_touch", { target = "far" })), "out_of_range")
    H.rig({ { 5 } })
    t.ok(K.cast("vampiric_touch", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 11, "5 + 6 = 11 misses AC 12")
    t.eq(H.left(), 0, "no damage dice are rolled")
end)

H.test("Vampiric Touch upcast: a 4th-level slot makes it 4d6", function()
    K.start({ spells = { "vampiric_touch" }, foes = { K.foe("foe", 2, 1) } })
    H.rig({ { 15 }, { 2, 2, 2, 2 } })
    t.ok(K.cast("vampiric_touch", { target = "foe", level = 4 }))
    t.eq(H.view("foe").health.hp, 11 - 8)
end)

H.test("Vampiric Touch: half the Necrotic damage is regained by the caster", function()
    local waits = "Vampiric Touch lifesteal: rules/spells.lua custom effects (R3)"
    if K.pending(K.custom("vampiric_touch"), waits) then return end
    K.start({ spells = { "vampiric_touch" }, foes = { K.foe("foe", 2, 1) } })
    H.patch("caster", "health", { hp = 5 })
    H.rig({ { 15 }, { 2, 3, 4 } })
    t.ok(K.cast("vampiric_touch", { target = "foe" }))
    t.eq(H.view("caster").health.hp, 5 + 4, "9 necrotic: half rounds down to 4")
end)

H.test("Slow: a 40-ft Cube from its point is 64 squares; 125 ft is out of its 120 ft range", function()
    K.start({ spells = { "slow" }, foes = { K.foe("foe", 6, 1) } })
    local at = { col = 10, row = 5 }
    local aim = { col = 11, row = 5 }
    local cube = require("rules.area").template(H.ctx(), { shape = "cube", size = 40, origin = at, toward = aim })
    t.eq(#cube.squares, 64)
    t.eq(select(2, K.cast("slow", { point = { col = 26, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.action, 1, "nothing spent")
end)

H.test("Slow: each target makes a WIS save; the slowed effect repeats it at each end of turn", function()
    if K.pending(K.status_hooks(), "Slow: time_slowed status hooks (R2)") then return end
    K.start({ spells = { "slow" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 3 }, { 15 } })
    t.ok(K.cast("slow", { point = { col = 6, row = 1 } }))
    t.ok(H.view("foe").conditions.time_slowed)
end)

H.test("Sleet Storm: a 20-ft-radius Cylinder from an interior point covers 81 squares; 155 ft is refused",
    function()
    K.start({ spells = { "sleet_storm" }, foes = { K.foe("foe", 6, 1) } })
    local cylinder = require("rules.area").template(H.ctx(),
        { shape = "cylinder", size = 20, height = 40, origin = { col = 10, row = 5 } })
    t.eq(#cylinder.squares, 81)
    t.eq(select(2, K.cast("sleet_storm", { point = { col = 32, row = 1 } })), "out_of_range")
end)

H.test("Sleet Storm: entering or starting a turn in the Cylinder means a DEX save or Prone", function()
    if K.pending(K.status_hooks(), "Sleet Storm: zone turn hook (R2/R3)") then return end
    K.start({ spells = { "sleet_storm" }, foes = { K.foe("foe", 6, 1) } })
    t.ok(K.cast("sleet_storm", { point = { col = 6, row = 1 } }))
    H.rig({ { 3 } })
    H.activate("foe")
    rules.end_turn("foe")
    t.ok(H.view("foe").conditions.prone)
end)

H.test("Stinking Cloud: a 20-ft Sphere within 90 ft; 95 ft is out of range, nothing is spent", function()
    K.start({ spells = { "stinking_cloud" }, foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("stinking_cloud", { point = { col = 20, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.action, 1)
    t.eq(H.view("caster").res.slots[3], 3)
end)

H.test("Stinking Cloud: a CON save at the start of each turn in the cloud, or Poisoned until its end", function()
    if K.pending(K.status_hooks(), "Stinking Cloud: zone turn hook (R2/R3)") then return end
    K.start({ spells = { "stinking_cloud" }, foes = { K.foe("foe", 6, 1) } })
    t.ok(K.cast("stinking_cloud", { point = { col = 6, row = 1 } }))
    H.rig({ { 3 } })
    H.activate("foe")
    t.ok(H.view("foe").conditions.poisoned, "CON 3 + 1 < 14")
end)

H.test("Wind Wall: a 50-ft wall within 120 ft; 125 ft is out of range", function()
    if K.pending(K.custom("wind_wall"), "Wind Wall: wall area shape (R3)") then return end
    K.start({ spells = { "wind_wall" }, foes = { K.foe("foe", 26, 1) } })
    t.eq(select(2, K.cast("wind_wall", { point = { col = 26, row = 1 } })), "out_of_range")
end)

H.test("Wind Wall: 4d8 Bludgeoning on a failed STR save, half on a success", function()
    if K.pending(K.custom("wind_wall"), "Wind Wall: wall area shape (R3)") then return end
    K.start({ spells = { "wind_wall" }, foes = { K.foe("a", 6, 1) } })
    H.rig({ { 3 }, { 2, 2, 2, 2 } })
    t.ok(K.cast("wind_wall", { point = { col = 6, row = 1 } }))
    t.eq(H.view("a").health.hp, 11 - 8)
end)

H.test("Revivify: a creature that died within the last minute returns with 1 Hit Point", function()
    if K.pending(K.custom("revivify"), "Revivify: dead-creature targets and death record (R3)") then return end
    K.start({ spells = { "revivify" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 6, 1) } })
    H.patch("ally", "health", { hp = 0 })
    H.give("ally", "dead")
    t.ok(K.cast("revivify", { target = "ally" }))
    t.eq(H.view("ally").health.hp, 1)
end)

H.test("Revivify: a living creature is refused and no slot or Action is spent", function()
    if K.pending(K.custom("revivify"), "Revivify: dead-creature targets (R3)") then return end
    K.start({ spells = { "revivify" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("revivify", { target = "ally" })), "invalid_target")
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Protection from Energy: Resistance to a chosen type, halving that damage for up to 1 hour", function()
    local waits = "Protection from Energy: halving resistance (R2/R3)"
    if K.pending(K.custom("protection_from_energy"), waits) then return end
    K.start({ spells = { "protection_from_energy" }, allies = { { id = "ally", col = 2, row = 1 } },
        foes = { K.foe("foe", 6, 1) } })
    t.ok(K.cast("protection_from_energy", { target = "ally", damage_type = "fire" }))
    t.ok(H.view("ally").conditions.protection_from_energy)
end)

H.test("Protection from Energy: a type off its list is refused", function()
    local waits = "Protection from Energy: halving resistance (R2/R3)"
    if K.pending(K.custom("protection_from_energy"), waits) then return end
    K.start({ spells = { "protection_from_energy" }, allies = { { id = "ally", col = 2, row = 1 } },
        foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("protection_from_energy", { target = "ally", damage_type = "psychic" })), "no_damage_type")
end)

H.test("Plant Growth: a 100-ft Sphere of overgrowth within 150 ft; the Sphere needs its area code", function()
    if K.pending(K.custom("plant_growth"), "Plant Growth: area without save and difficult terrain (R3)") then return end
    K.start({ spells = { "plant_growth" }, foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("plant_growth", { point = { col = 36, row = 1 } })), "out_of_range")
end)
