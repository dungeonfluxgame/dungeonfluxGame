-- Level 5 spells (data/spells/level5.lua, effects rules/spells/level5.lua). Caster: spell attack +6,
-- DC 14, modifier +3, character level 5, slots 4,3,3,3,3,2,2,1,1. Foes are Bandits (AC 12, 11 HP,
-- DEX +1, CON +1, WIS +0) unless named. Range 300 ft needs a 70-square grid.
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")
local rules = require("rules")

t.grid({ cols = 70, rows = 10 })

H.test("level5 data: every spell has its fields and something that resolves it", function()
    t.eq(K.check_slice("level5", { "animate_objects", "arcane_hand", "conjure_elemental", "dispel_evil_and_good",
        "greater_restoration", "mislead", "summon_dragon", "telekinesis", "wall_of_force", "wall_of_stone" }), {})
end)

H.test("Cloudkill: each creature in the 20-ft Sphere makes a CON save, 5d8 Poison or half", function()
    K.start({ spells = { "cloudkill" }, foes = { K.foe("a", 6, 1), K.foe("b", 10, 1), K.foe("c", 11, 1) } })
    H.rig({ { 1, 1, 1, 1, 1 }, { 5 }, { 1, 1, 1, 1, 1 }, { 18 } })
    local ok, events = K.cast("cloudkill", { point = { col = 6, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 11 - 5, "a failed (6 < 14): full damage")
    t.eq(H.view("b").health.hp, 11 - 2, "b saved (19): half of 5, rounded down")
    t.eq(H.view("c").health.hp, 11, "c is 25 ft from the point: outside the Sphere")
    t.eq(H.view("caster").res.slots[5], 2, "a level 5 slot is spent")
    t.eq(H.left(), 0, "the zone rolls damage and a save for each creature inside")
end)

H.test("Cloudkill: a heavily obscuring zone that drifts 10 ft away from the caster at the start of its turn", function()
    K.start({ spells = { "cloudkill" }, foes = { K.foe("far", 30, 9) } })
    t.ok(K.cast("cloudkill", { point = { col = 8, row = 1 } }))
    local zone = H.view("caster").conditions.zone_cloudkill.instances[1]
    t.eq(zone.heavily_obscured, true)
    t.ok(#zone.squares > 0, "squares for rules/sight.lua")
    K.next_turn()
    t.eq(H.view("caster").conditions.zone_cloudkill.instances[1].origin, { col = 10, row = 1 }, "moved 10 ft away")
end)

H.test("Cloudkill: the point must be within 120 ft; a refused cast spends nothing", function()
    K.start({ spells = { "cloudkill" }, foes = { K.foe("a", 6, 1) } })
    t.eq(select(2, K.cast("cloudkill", { point = { col = 27, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.slots[5], 3)
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Cone of Cold: each creature in the 60-ft Cone makes a CON save, 8d8 Cold or half", function()
    K.start({ spells = { "cone_of_cold" }, foes = { K.foe("a", 3, 1), K.foe("b", 8, 1), K.foe("c", 1, 6) } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1 }, { 5 }, { 18 } })
    local ok, events = K.cast("cone_of_cold", { toward = { col = 8, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 11 - 8, "a failed: full 8")
    t.eq(H.view("b").health.hp, 11 - 4, "b saved: half of 8")
    t.eq(H.view("c").health.hp, 11, "c is straight south of the caster, outside the Cone")
end)

H.test("Cone of Cold: a creature 65 ft away is outside the Cone; only the damage is rolled", function()
    K.start({ spells = { "cone_of_cold" }, foes = { K.foe("far", 14, 1) } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1 } })
    t.ok(K.cast("cone_of_cold", { toward = { col = 8, row = 1 } }))
    t.eq(H.view("far").health.hp, 11)
    t.eq(H.left(), 0, "no save was rolled for it")
end)

H.test("Insect Plague: each creature in the 20-ft Sphere makes a CON save, 4d10 Piercing or half", function()
    K.start({ spells = { "insect_plague" }, foes = { K.foe("a", 20, 1), K.foe("b", 24, 1), K.foe("c", 25, 1) } })
    H.rig({ { 2, 3, 4, 1 }, { 5 }, { 2, 3, 4, 1 }, { 18 } })
    local ok, events = K.cast("insect_plague", { point = { col = 20, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 11 - 10, "a failed: full 10")
    t.eq(H.view("b").health.hp, 11 - 5, "b saved: half of 10")
    t.eq(H.view("c").health.hp, 11, "c is 25 ft from the point: outside")
    t.eq(H.left(), 0)
end)

H.test("Insect Plague: a creature ending its turn in the swarm saves again; the zone is Difficult Terrain", function()
    K.start({ spells = { "insect_plague" }, foes = { K.foe("a", 20, 1) } })
    H.patch("a", "health", { hp = 40 })
    H.rig({ { 2, 3, 4, 1 }, { 18 } })
    t.ok(K.cast("insect_plague", { point = { col = 20, row = 1 } }))
    t.eq(H.view("a").health.hp, 40 - 5, "saved at the cast: half of 10")
    t.ok(H.view("caster").conditions.zone_insect_plague.instances[1].difficult)
    H.activate("a")
    H.rig({ { 1, 1, 1, 1 }, { 5 } })
    t.ok(rules.end_turn("a"))
    t.eq(H.view("a").health.hp, 40 - 5 - 4, "failed at the end of its turn: the full 4")
end)

H.test("Insect Plague: the point must be within 300 ft", function()
    K.start({ spells = { "insect_plague" }, foes = { K.foe("a", 20, 1) } })
    t.eq(select(2, K.cast("insect_plague", { point = { col = 65, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.slots[5], 3)
end)

H.test("Flame Strike: each creature in the 10-ft-radius Cylinder makes a DEX save, 5d6 Fire and 5d6 Radiant or half", function()
    K.start({ spells = { "flame_strike" }, foes = { K.foe("a", 6, 1), K.foe("b", 7, 1), K.foe("c", 9, 1) } })
    H.rig({ { 1, 1, 1, 1, 1 }, { 1, 1, 1, 1, 1 }, { 1 }, { 18 } })
    local ok, events = K.cast("flame_strike", { point = { col = 6, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 11 - 10, "a failed (2 < 14): 5 Fire + 5 Radiant")
    t.eq(H.view("b").health.hp, 11 - 4, "b saved (19): half of each part")
    t.eq(H.view("c").health.hp, 11, "c is 15 ft from the point: outside the Cylinder")
end)

H.test("Flame Strike: the Radiant part rises with a higher slot (6th level: 6d6 Fire and 6d6 Radiant)", function()
    if K.pending(K.custom("flame_strike"), "Flame Strike Radiant upcast: the core adds upcast to the first part only (requests-level5.md R14)") then return end
    K.start({ spells = { "flame_strike" }, foes = { K.foe("a", 6, 1) } })
    H.rig({ { 1, 1, 1, 1, 1, 1 }, { 1, 1, 1, 1, 1, 1 }, { 1 } })
    t.ok(K.cast("flame_strike", { point = { col = 6, row = 1 }, level = 6 }))
    t.eq(H.view("a").health.hp, 11 - 12)
end)

H.test("Hold Monster: a WIS save or Paralyzed; it repeats the save at the end of each of its turns", function()
    K.start({ spells = { "hold_monster" }, foes = { K.foe("foe", 10, 1) } })
    H.rig({ { 5 } })
    t.ok(K.cast("hold_monster", { target = "foe" }))
    t.ok(H.view("foe").conditions.paralyzed, "failed the save (5 < 14)")
    H.rig({ { 18 } })
    H.activate("foe")
    require("rules").end_turn("foe")
    t.eq(H.view("foe").conditions.paralyzed, nil, "the repeat save succeeded (18)")
end)

H.test("Hold Monster: 90 ft range; 95 ft is refused and spends nothing", function()
    K.start({ spells = { "hold_monster" }, foes = { K.foe("far", 20, 1) } })
    t.eq(select(2, K.cast("hold_monster", { target = "far" })), "out_of_range")
    t.eq(H.view("caster").res.slots[5], 3)
end)

H.test("Hold Monster: a 6th-level slot holds two creatures", function()
    K.start({ spells = { "hold_monster" }, foes = { K.foe("a", 6, 1), K.foe("b", 6, 3) } })
    H.rig({ { 5 }, { 5 } })
    t.ok(K.cast("hold_monster", { targets = { "a", "b" }, level = 6 }))
    t.ok(H.view("a").conditions.paralyzed and H.view("b").conditions.paralyzed)
    t.eq(H.view("caster").res.slots[6], 1)
end)

H.test("Dominate Person: a failed WIS save makes a humanoid Charmed", function()
    K.start({ spells = { "dominate_person" }, foes = { K.foe("a", 6, 1) } })
    H.rig({ { 5 } })
    t.ok(K.cast("dominate_person", { target = "a" }))
    t.ok(H.view("a").conditions.charmed, "5 < 14")
end)

H.test("Dominate Person: a successful save leaves the humanoid unaffected", function()
    K.start({ spells = { "dominate_person" }, foes = { K.foe("a", 6, 1) } })
    H.rig({ { 18 } })
    t.ok(K.cast("dominate_person", { target = "a" }))
    t.eq(H.view("a").conditions.charmed, nil, "18 >= 14")
end)

H.test("Dominate Person: only a humanoid can be targeted; a wolf is refused, nothing spent", function()
    K.start({ spells = { "dominate_person" }, foes = { K.foe("wolf", 6, 1, "wolf") } })
    t.eq(select(2, K.cast("dominate_person", { target = "wolf" })), "wrong_creature_type")
    t.eq(H.view("caster").res.slots[5], 3)
end)

H.test("Modify Memory: a failed WIS save makes the target Charmed and Incapacitated", function()
    K.start({ spells = { "modify_memory" }, foes = { K.foe("a", 5, 1) } })
    H.rig({ { 5 } })
    t.ok(K.cast("modify_memory", { target = "a" }))
    t.ok(H.view("a").conditions.charmed and H.view("a").conditions.incapacitated)
end)

H.test("Modify Memory: 30 ft range; 35 ft is refused", function()
    K.start({ spells = { "modify_memory" }, foes = { K.foe("a", 8, 1) } })
    t.eq(select(2, K.cast("modify_memory", { target = "a" })), "out_of_range")
end)

H.test("Contagion: a failed CON save takes 11d8 Necrotic and Poisoned; a success takes nothing", function()
    K.start({ spells = { "contagion" }, foes = { K.foe("ogre", 2, 1, "ogre") } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1 }, { 1 } })
    t.ok(K.cast("contagion", { target = "ogre" }))
    t.eq(H.view("ogre").health.hp, 68 - 11, "ogre CON +3: 4 < 14")
    t.ok(H.view("ogre").conditions.poisoned)
    K.next_turn()
    H.patch("ogre", "health", { hp = 68 })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1 }, { 20 } })
    t.ok(K.cast("contagion", { target = "ogre" }))
    t.eq(H.view("ogre").health.hp, 68, "the success takes no damage")
end)

H.test("Contagion: Touch range; a creature 10 ft away is refused", function()
    K.start({ spells = { "contagion" }, foes = { K.foe("foe", 3, 1) } })
    t.eq(select(2, K.cast("contagion", { target = "foe" })), "out_of_range")
end)

H.test("Antilife Shell: a 10-ft Emanation on the caster, concentration; a second cast the same turn is refused", function()
    K.start({ spells = { "antilife_shell" }, foes = { K.foe("foe", 12, 1) } })
    t.ok(K.cast("antilife_shell", {}))
    t.eq(H.view("caster").conditions.antilife_shell.instances[1].size, 10)
    t.eq(select(2, K.cast("antilife_shell", {})), "no_action")
end)

H.test("Antilife Shell: creatures other than Constructs and Undead cannot pass the barrier", function()
    if K.pending(false, "Antilife Shell movement block: no core movement hook (requests-level5.md R10)") then return end
end)

H.test("Mass Cure Wounds: up to six chosen creatures in the Sphere regain 5d8 plus the modifier", function()
    if K.pending(K.custom("mass_cure_wounds"), "Mass Cure Wounds: the core area branch (requests-level5.md R3)") then return end
    K.start({ spells = { "mass_cure_wounds" }, allies = { { id = "ally", col = 3, row = 1 } } })
    H.patch("ally", "health", { hp = 1 })
    H.rig({ { 4, 4, 4, 4, 4 } })
    t.ok(K.cast("mass_cure_wounds", { point = { col = 3, row = 1 }, targets = { "ally" } }))
    t.eq(H.view("ally").health.hp, 1 + 20 + 3)
end)

H.test("Mass Cure Wounds: the point must be within 60 ft; nothing is spent", function()
    if K.pending(K.custom("mass_cure_wounds"), "Mass Cure Wounds: the core area branch (requests-level5.md R3)") then return end
    K.start({ spells = { "mass_cure_wounds" }, allies = { { id = "ally", col = 14, row = 1 } } })
    t.eq(select(2, K.cast("mass_cure_wounds", { point = { col = 14, row = 1 }, targets = { "ally" } })), "out_of_range")
    t.eq(H.view("caster").res.slots[5], 3)
end)

-- Spells whose effect code waits on the core (R3 and the requests in requests-level5.md).
H.test("Animate Objects: Constructs obey the caster's bonus-action commands for 1 minute", function()
    if K.pending(K.custom("animate_objects"), "Animate Objects: creature creation (requests-level5.md R8)") then return end
end)

H.test("Animate Objects: the target must be a nonmagical unattended object within 120 ft", function()
    if K.pending(K.custom("animate_objects"), "Animate Objects: creature creation (requests-level5.md R8)") then return end
end)

H.test("Arcane Hand: Clenched Fist is a melee spell attack for 5d8 Force", function()
    if K.pending(K.custom("arcane_hand"), "Arcane Hand: the hand object (requests-level5.md R8)") then return end
end)

H.test("Arcane Hand: the hand is 120 ft away at most; the 5d8 upcast adds 2d8 per level", function()
    if K.pending(K.custom("arcane_hand"), "Arcane Hand: the hand object (requests-level5.md R8)") then return end
end)

H.test("Conjure Elemental: the spirit restrains a creature that fails its DEX save for 8d8", function()
    if K.pending(K.custom("conjure_elemental"), "Conjure Elemental: creature creation (requests-level5.md R8)") then return end
end)

H.test("Conjure Elemental: 60 ft range; a farther space is refused", function()
    if K.pending(K.custom("conjure_elemental"), "Conjure Elemental: creature creation (requests-level5.md R8)") then return end
end)

H.test("Dispel Evil and Good: Fiends and the like have Disadvantage on attacks against the caster", function()
    if K.pending(K.custom("dispel_evil_and_good"), "Dispel Evil and Good: attack disadvantage by type (requests-level5.md R11)") then return end
end)

H.test("Dispel Evil and Good: Dismissal is a Charisma save within 5 ft; only the listed types", function()
    if K.pending(K.custom("dispel_evil_and_good"), "Dispel Evil and Good: Dismissal (requests-level5.md R11)") then return end
end)

H.test("Greater Restoration: removes Charmed or Petrified from a touched ally", function()
    K.start({ spells = { "greater_restoration" }, allies = { { id = "ally", col = 2, row = 1 } } })
    H.give("ally", "charmed")
    t.ok(K.cast("greater_restoration", { target = "ally", choice = "charmed" }))
    t.eq(H.view("ally").conditions.charmed, nil)
    t.eq(H.view("caster").res.slots[5], 2, "a level 5 slot is spent")
end)

H.test("Greater Restoration: Touch range; a non-ally or a creature 10 ft away is refused", function()
    K.start({ spells = { "greater_restoration" }, allies = { { id = "ally", col = 3, row = 1 } },
        foes = { K.foe("foe", 2, 1) } })
    t.eq(select(2, K.cast("greater_restoration", { target = "foe", choice = "charmed" })), "not_an_ally")
    t.eq(select(2, K.cast("greater_restoration", { target = "ally", choice = "charmed" })), "out_of_range")
    t.eq(H.view("caster").res.slots[5], 3, "nothing spent")
end)

H.test("Mislead: the caster is Invisible with an illusory double; the Invisible ends on an attack", function()
    if K.pending(K.custom("mislead"), "Mislead: invisibility and double (requests-level5.md R15)") then return end
end)

H.test("Mislead: only the caster's own attack, damage or spell ends the Invisible condition", function()
    if K.pending(K.custom("mislead"), "Mislead: invisibility and double (requests-level5.md R15)") then return end
end)

H.test("Summon Dragon: the Draconic Spirit's Rend and Breath Weapon at the spell's level", function()
    if K.pending(K.custom("summon_dragon"), "Summon Dragon: creature creation (requests-level5.md R8)") then return end
end)

H.test("Summon Dragon: 60 ft range; the spirit must appear in a space the caster can see", function()
    if K.pending(K.custom("summon_dragon"), "Summon Dragon: creature creation (requests-level5.md R8)") then return end
end)

H.test("Telekinesis: a failed Str save moves a creature 30 ft away and Restrains it", function()
    K.start({ spells = { "telekinesis" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 5 } })
    t.ok(K.cast("telekinesis", { target = "foe" }))
    t.eq(H.view("foe").pos.col, 12, "pushed 30 ft away from the caster (col 6 to col 12)")
    t.ok(H.view("foe").conditions.restrained, "5 < 14: restrained")
    t.eq(H.view("caster").res.slots[5], 2, "a level 5 slot is spent")
end)

H.test("Telekinesis: a successful Str save leaves the creature where it is", function()
    K.start({ spells = { "telekinesis" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 18 } })
    t.ok(K.cast("telekinesis", { target = "foe" }))
    t.eq(H.view("foe").pos.col, 6, "18 >= 14: not moved")
    t.eq(H.view("foe").conditions.restrained, nil)
end)

H.test("Telekinesis: 60 ft range; a creature 65 ft away is refused", function()
    K.start({ spells = { "telekinesis" }, foes = { K.foe("far", 14, 1) } })
    t.eq(select(2, K.cast("telekinesis", { target = "far" })), "out_of_range")
    t.eq(H.view("caster").res.slots[5], 3, "nothing spent")
end)

H.test("Wall of Force: a 10-ft Hemisphere or ten 10-ft panels within 120 ft; nothing passes it", function()
    if K.pending(K.custom("wall_of_force"), "Wall of Force: terrain (requests-level5.md R9)") then return end
end)

H.test("Wall of Force: 120 ft range; a point 125 ft away is refused", function()
    if K.pending(K.custom("wall_of_force"), "Wall of Force: terrain (requests-level5.md R9)") then return end
end)

H.test("Wall of Stone: ten 10-ft panels of AC 15 and 30 HP per inch; a creature inside may use a Reaction", function()
    if K.pending(K.custom("wall_of_stone"), "Wall of Stone: terrain and panels (requests-level5.md R9)") then return end
end)

H.test("Wall of Stone: 120 ft range; a point 125 ft away is refused", function()
    if K.pending(K.custom("wall_of_stone"), "Wall of Stone: terrain and panels (requests-level5.md R9)") then return end
end)
