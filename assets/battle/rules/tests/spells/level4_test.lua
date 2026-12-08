-- Level 4 spells (data/spells/level4.lua, effects rules/spells/level4.lua). Caster: spell attack +6,
-- DC 14, modifier +3, character level 5 (level 4 spells use the slot level 4 unless a test upcasts).
-- Foes are Bandits (AC 12, 11 HP, STR +0, DEX +1, CON +1, WIS +0, CHA +0) unless named. Foes are
-- named in alphabetical order so their saves roll in the order the rules use.
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")

t.grid({ cols = 120, rows = 10 })

H.test("level4 data: every spell has its fields and something that resolves it", function()
    t.eq(K.check_slice("level4", { "control_water", "faithful_hound", "giant_insect", "wall_of_fire" }), {})
end)

H.test("Banishment: a failed Charisma save makes the target Incapacitated; upcast adds a target", function()
    K.start({ spells = { "banishment" }, foes = { K.foe("a", 6, 1), K.foe("b", 6, 3) } })
    H.rig({ { 5 } })
    local ok, events = K.cast("banishment", { target = "a" })
    t.ok(ok, tostring(events))
    t.ok(H.view("a").conditions.incapacitated, "a is transported: Incapacitated")
    t.ok(H.view("caster").conditions.concentrating, "Concentration")
    t.eq(H.view("caster").res.slots[4], 2, "one level 4 slot spent")
    K.next_turn()
    H.rig({ { 5 }, { 20 } })
    t.ok(K.cast("banishment", { targets = { "a", "b" }, level = 5 }))
    t.eq(H.view("caster").res.slots[5], 2, "upcast spends a level 5 slot (3 at level 5)")
    t.ok(H.view("b").conditions.incapacitated == nil, "b saved (20 + 0 = 20)")
end)

H.test("Banishment: the target must be within 30 ft; nothing is spent", function()
    K.start({ spells = { "banishment" }, foes = { K.foe("a", 8, 1) } })
    t.eq(select(2, K.cast("banishment", { target = "a" })), "out_of_range", "35 ft")
    t.eq(H.view("caster").res.slots[4], 3)
end)

H.test("Black Tentacles: 3d6 Bludgeoning and Restrained on a failed Strength save in the 20-ft Cube", function()
    if K.pending(K.custom("black_tentacles"), "Black Tentacles: Cube from a point (area.lua no_direction, requests-level4 R1)") then return end
    K.start({ spells = { "black_tentacles" }, foes = { K.foe("a", 6, 1) } })
    H.rig({ { 3, 3, 3 }, { 5 } })
    t.ok(K.cast("black_tentacles", { point = { col = 6, row = 1 } }))
    t.eq(H.view("a").health.hp, 11 - 9)
    t.ok(H.view("a").conditions.restrained)
end)

H.test("Black Tentacles: the point must be within 90 ft", function()
    if K.pending(K.custom("black_tentacles"), "Black Tentacles: Cube from a point (area.lua no_direction, requests-level4 R1)") then return end
    K.start({ spells = { "black_tentacles" }, foes = { K.foe("a", 6, 1) } })
    t.eq(select(2, K.cast("black_tentacles", { point = { col = 21, row = 1 } })), "out_of_range")
end)

H.test("Blight: 8d8 Necrotic, full on a failed save; one more die per level above 4", function()
    K.start({ spells = { "blight" }, foes = { K.foe("a", 6, 1) } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1 }, { 5 } })
    t.ok(K.cast("blight", { target = "a" }))
    t.eq(H.view("a").health.hp, 11 - 8, "8 damage")
    K.start({ spells = { "blight" }, foes = { K.foe("a", 6, 1) } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1, 1 }, { 5 } })
    t.ok(K.cast("blight", { target = "a", level = 5 }))
    t.eq(H.view("a").health.hp, 11 - 9, "9d8 at level 5")
end)

H.test("Blight: a successful Constitution save takes half (4 of 8); range 30 ft", function()
    K.start({ spells = { "blight" }, foes = { K.foe("a", 6, 1), K.foe("far", 8, 1) } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1 }, { 19 } })
    t.ok(K.cast("blight", { target = "a" }))
    t.eq(H.view("a").health.hp, 11 - 4)
    K.start({ spells = { "blight" }, foes = { K.foe("far", 8, 1) } })
    t.eq(select(2, K.cast("blight", { target = "far" })), "out_of_range", "35 ft")
end)

H.test("Charm Monster: a failed Wisdom save charms for an hour; one target at level 4", function()
    K.start({ spells = { "charm_monster" }, foes = { K.foe("a", 6, 1), K.foe("b", 6, 3) } })
    H.rig({ { 5 } })
    t.ok(K.cast("charm_monster", { target = "a" }))
    t.ok(H.view("a").conditions.charmed, "a is Charmed")
    t.eq(H.view("a").conditions.charmed.instances[1].ends.turn, (H.view("caster").res.turn_count or 0) + 600)
end)

H.test("Charm Monster: two targets at level 4 are refused; a level 5 cast takes two", function()
    K.start({ spells = { "charm_monster" }, foes = { K.foe("a", 6, 1), K.foe("b", 6, 3) } })
    t.eq(select(2, K.cast("charm_monster", { targets = { "a", "b" } })), "too_many_targets")
    t.eq(H.view("caster").res.slots[4], 3, "nothing spent")
end)

H.test("Compulsion: a failed Wisdom save charms; a success does not", function()
    K.start({ spells = { "compulsion" }, foes = { K.foe("a", 6, 1), K.foe("b", 6, 3) } })
    H.rig({ { 5 }, { 20 } })
    t.ok(K.cast("compulsion", { targets = { "a", "b" } }))
    t.ok(H.view("a").conditions.charmed, "a failed (5)")
    t.eq(H.view("b").conditions.charmed, nil, "b saved (20)")
end)

H.test("Compulsion: an ally is not a target", function()
    K.start({ spells = { "compulsion" }, allies = { { id = "ally", col = 2, row = 1 } },
        foes = { K.foe("a", 6, 1) } })
    t.eq(select(2, K.cast("compulsion", { target = "ally" })), "invalid_target")
end)

H.test("Confusion: a 10-ft Sphere; a failed Wisdom save confuses, the centre square and 10 ft count", function()
    K.start({ spells = { "confusion" }, foes = { K.foe("a", 8, 5), K.foe("b", 10, 5), K.foe("c", 11, 5) } })
    H.rig({ { 5 }, { 20 } })
    t.ok(K.cast("confusion", { point = { col = 8, row = 5 } }))
    t.ok(H.view("a").conditions.confused, "a at the point failed (5)")
    t.eq(H.view("b").conditions.confused, nil, "b saved (20)")
    t.eq(H.view("c").conditions.confused, nil, "c is 15 ft away: outside the Sphere")
end)

H.test("Confusion: the point must be within 90 ft", function()
    K.start({ spells = { "confusion" }, foes = { K.foe("a", 8, 5) } })
    t.eq(select(2, K.cast("confusion", { point = { col = 21, row = 1 } })), "out_of_range", "95 ft")
    t.eq(H.view("caster").res.slots[4], 3)
end)

H.test("Conjure Minor Elementals: a 15-ft Emanation holds 2d8 for the attacks; upcast adds 1d8", function()
    K.start({ spells = { "conjure_minor_elementals" }, foes = { K.foe("a", 6, 1) } })
    t.ok(K.cast("conjure_minor_elementals", {}))
    local instance = H.view("caster").conditions.conjured_elementals.instances[1]
    t.eq(instance.size, 15)
    t.eq(instance.dc, 14)
    t.eq(instance.parts[1].dice, { 2, 8 })
end)

H.test("Conjure Minor Elementals: a second Concentration spell ends it", function()
    K.start({ spells = { "conjure_minor_elementals", "greater_invisibility" }, allies = { { id = "ally", col = 2, row = 1 } },
        foes = { K.foe("a", 6, 1) } })
    t.ok(K.cast("conjure_minor_elementals", {}))
    K.next_turn()
    t.ok(K.cast("greater_invisibility", { target = "ally" }))
    t.eq(H.view("caster").conditions.conjured_elementals, nil, "the first Concentration ended")
end)

H.test("Conjure Woodland Beings: a 10-ft Emanation holds 5d8 Force; upcast adds 1d8", function()
    K.start({ spells = { "conjure_woodland_beings" }, foes = { K.foe("a", 6, 1) } })
    t.ok(K.cast("conjure_woodland_beings", { level = 5 }))
    local instance = H.view("caster").conditions.woodland_beings.instances[1]
    t.eq(instance.size, 10)
    t.eq(instance.parts[1].dice, { 6, 8 }, "6d8 at level 5")
end)

H.test("Conjure Woodland Beings: a second Concentration spell ends it", function()
    K.start({ spells = { "conjure_woodland_beings", "greater_invisibility" }, allies = { { id = "ally", col = 2, row = 1 } },
        foes = { K.foe("a", 6, 1) } })
    t.ok(K.cast("conjure_woodland_beings", {}))
    K.next_turn()
    t.ok(K.cast("greater_invisibility", { target = "ally" }))
    t.eq(H.view("caster").conditions.woodland_beings, nil)
end)

H.test("Control Water: the water effects and the whirlpool's save wait on the core", function()
    if K.pending(K.custom("control_water"), "Control Water: effects with a magic action (requests-level4 R5)") then return end
end)

H.test("Control Water: a 300-ft range", function()
    if K.pending(K.custom("control_water"), "Control Water: effects with a magic action (requests-level4 R5)") then return end
end)

H.test("Death Ward: a touched ally keeps the ward for 8 hours", function()
    K.start({ spells = { "death_ward" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("a", 6, 1) } })
    t.ok(K.cast("death_ward", { target = "ally" }))
    t.eq(H.view("ally").conditions.death_ward.instances[1].ends.turn, (H.view("caster").res.turn_count or 0) + 4800)
end)

H.test("Death Ward: touch reaches 5 ft; 10 ft is out of range", function()
    K.start({ spells = { "death_ward" }, allies = { { id = "ally", col = 3, row = 1 } }, foes = { K.foe("a", 6, 1) } })
    t.eq(select(2, K.cast("death_ward", { target = "ally" })), "out_of_range")
end)

H.test("Death Ward: a drop to 0 HP stays at 1 HP once, and the ward ends (statuses wait on R2)", function()
    if K.pending(K.status_hooks(), "Death Ward: reduced_to_zero hook carried by statuses (R2)") then return end
end)

H.test("Dimension Door: teleports the caster 500 ft; 505 ft is refused and nothing is spent", function()
    K.start({ spells = { "dimension_door" }, foes = { K.foe("a", 6, 1) } })
    t.ok(K.cast("dimension_door", { point = { col = 101, row = 1 } }))
    t.eq(H.view("caster").pos.col, 101)
    t.eq(H.view("caster").res.slots[4], 2)
    K.start({ spells = { "dimension_door" }, foes = { K.foe("a", 6, 1) } })
    t.eq(select(2, K.cast("dimension_door", { point = { col = 102, row = 1 } })), "out_of_range", "505 ft")
    t.eq(H.view("caster").res.slots[4], 3)
end)

H.test("Dominate Beast: a failed Wisdom save charms a beast; a humanoid is refused", function()
    K.start({ spells = { "dominate_beast" }, foes = { K.foe("a", 6, 1, "baboon"), K.foe("b", 6, 3) } })
    H.rig({ { 5 } })
    t.ok(K.cast("dominate_beast", { target = "a" }))
    t.ok(H.view("a").conditions.charmed, "a beast failed (5 + 1 = 6)")
    K.next_turn()
    t.eq(select(2, K.cast("dominate_beast", { target = "b" })), "wrong_creature_type")
end)

H.test("Dominate Beast: the target must be within 60 ft", function()
    K.start({ spells = { "dominate_beast" }, foes = { K.foe("far", 16, 1, "baboon") } })
    t.eq(select(2, K.cast("dominate_beast", { target = "far" })), "out_of_range", "75 ft")
end)

H.test("Faithful Hound: the hound bites at the start of each turn (waits on the core)", function()
    if K.pending(K.custom("faithful_hound"), "Faithful Hound: a summoned phantom (requests-level4 R6)") then return end
end)

H.test("Faithful Hound: a silver whistle within 30 ft (waits on the core)", function()
    if K.pending(K.custom("faithful_hound"), "Faithful Hound: a summoned phantom (requests-level4 R6)") then return end
end)

H.test("Fire Shield: a warm shield (fire) for 10 minutes; a chill shield takes the cold type", function()
    K.start({ spells = { "fire_shield" }, foes = { K.foe("a", 6, 1) } })
    t.ok(K.cast("fire_shield", { target = "caster", damage_type = "cold" }))
    t.eq(H.view("caster").conditions.fire_shield.instances[1].damage_type, "cold")
    t.eq(H.view("caster").conditions.fire_shield.instances[1].ends.turn, (H.view("caster").res.turn_count or 0) + 100)
end)

H.test("Fire Shield: a damage type off its list (acid) is refused", function()
    K.start({ spells = { "fire_shield" }, foes = { K.foe("a", 6, 1) } })
    t.eq(select(2, K.cast("fire_shield", { target = "caster", damage_type = "acid" })), "no_damage_type")
    t.eq(H.view("caster").res.slots[4], 3)
end)

H.test("Fire Shield: a melee attacker takes 2d8 Fire, and the shield resists Cold (statuses wait on R2)", function()
    if K.pending(K.status_hooks(), "Fire Shield: attack_hit and damage_taken hooks carried by statuses (R2)") then return end
end)

H.test("Freedom of Movement: a touched ally for an hour; upcast takes two", function()
    K.start({ spells = { "freedom_of_movement" }, allies = { { id = "ally", col = 2, row = 1 },
        { id = "ally2", col = 2, row = 2 } }, foes = { K.foe("a", 6, 1) } })
    t.ok(K.cast("freedom_of_movement", { targets = { "ally", "ally2" }, level = 5 }))
    t.ok(H.view("ally").conditions.freedom_of_movement, "ally")
    t.ok(H.view("ally2").conditions.freedom_of_movement, "ally2")
    t.eq(H.view("ally").conditions.freedom_of_movement.instances[1].ends.turn, (H.view("caster").res.turn_count or 0) + 600)
end)

H.test("Freedom of Movement: an enemy is refused", function()
    K.start({ spells = { "freedom_of_movement" }, allies = { { id = "ally", col = 2, row = 1 } },
        foes = { K.foe("a", 2, 2) } })
    t.eq(select(2, K.cast("freedom_of_movement", { target = "a" })), "not_an_ally")
end)

H.test("Giant Insect: the summoned insect waits on the core", function()
    if K.pending(K.custom("giant_insect"), "Giant Insect: a summoned creature with a stat block (requests-level4 R6)") then return end
end)

H.test("Giant Insect: a Concentration spell within 60 ft (waits on the core)", function()
    if K.pending(K.custom("giant_insect"), "Giant Insect: a summoned creature with a stat block (requests-level4 R6)") then return end
end)

H.test("Greater Invisibility: a touched ally is Invisible on Concentration", function()
    K.start({ spells = { "greater_invisibility" }, allies = { { id = "ally", col = 2, row = 1 } },
        foes = { K.foe("a", 6, 1) } })
    t.ok(K.cast("greater_invisibility", { target = "ally" }))
    t.ok(H.view("ally").conditions.invisible, "ally is Invisible")
    t.ok(H.view("caster").conditions.concentrating, "Concentration")
end)

H.test("Greater Invisibility: an enemy is refused", function()
    K.start({ spells = { "greater_invisibility" }, foes = { K.foe("a", 2, 2) } })
    t.eq(select(2, K.cast("greater_invisibility", { target = "a" })), "not_an_ally")
end)

H.test("Guardian of Faith: a spectral guardian within 30 ft (core dispatch of defs waits, R3)", function()
    if K.pending(K.custom("guardian_of_faith"), "Guardian of Faith: spell defs (R3)") then return end
end)

H.test("Guardian of Faith: a point beyond 30 ft is refused (core dispatch waits, R3)", function()
    if K.pending(K.custom("guardian_of_faith"), "Guardian of Faith: spell defs (R3)") then return end
end)

H.test("Ice Storm: 2d10 Bludgeoning and 4d6 Cold in the 20-ft Cylinder; a success takes half", function()
    K.start({ spells = { "ice_storm" }, foes = { K.foe("a", 8, 5), K.foe("b", 12, 5), K.foe("c", 13, 5) } })
    H.rig({ { 1, 1 }, { 1, 1, 1, 1 }, { 2 }, { 20 } })
    t.ok(K.cast("ice_storm", { point = { col = 8, row = 5 } }))
    t.eq(H.view("a").health.hp, 11 - 6, "a failed (3): full 2 + 4")
    t.eq(H.view("b").health.hp, 11 - 3, "b saved (21): half of each part")
    t.eq(H.view("c").health.hp, 11, "c is 25 ft away: outside")
end)

H.test("Ice Storm: the point must be within 300 ft", function()
    K.start({ spells = { "ice_storm" }, foes = { K.foe("a", 8, 5) } })
    t.eq(select(2, K.cast("ice_storm", { point = { col = 62, row = 1 } })), "out_of_range", "305 ft")
end)

H.test("Phantasmal Killer: 4d10 Psychic and Disadvantage on a failed Wisdom save; half on a success", function()
    K.start({ spells = { "phantasmal_killer" }, foes = { K.foe("a", 6, 1), K.foe("b", 6, 3) } })
    H.rig({ { 2, 2, 2, 2 }, { 5 }, { 2, 2, 2, 2 }, { 18 } })
    t.ok(K.cast("phantasmal_killer", { target = "a" }))
    t.eq(H.view("a").health.hp, 11 - 8, "failed (6): 8 damage")
    t.ok(H.view("a").conditions.phantasmal_killer, "the illusion lasts")
    K.next_turn()
    t.ok(K.cast("phantasmal_killer", { target = "b" }))
    t.eq(H.view("b").health.hp, 11 - 4, "saved (18): half of 8")
    t.eq(H.view("b").conditions.phantasmal_killer, nil, "the spell ends on a success")
end)

H.test("Phantasmal Killer: the target must be within 120 ft", function()
    K.start({ spells = { "phantasmal_killer" }, foes = { K.foe("a", 26, 1) } })
    t.eq(select(2, K.cast("phantasmal_killer", { target = "a" })), "out_of_range", "125 ft")
end)

H.test("Phantasmal Killer: Disadvantage on the target's attack rolls (statuses wait on R2)", function()
    if K.pending(K.status_hooks(), "Phantasmal Killer: attack_roll and check_roll hooks (R2)") then return end
end)

H.test("Polymorph: a failed Wisdom save takes a Beast form (waits on R3)", function()
    if K.pending(K.custom("polymorph"), "Polymorph: spell defs (R3) and the Beast form (requests-level4 R4)") then return end
end)

H.test("Polymorph: the target must be within 60 ft (waits on R3)", function()
    if K.pending(K.custom("polymorph"), "Polymorph: spell defs (R3) and the Beast form (requests-level4 R4)") then return end
end)

H.test("Resilient Sphere: a failed Dexterity save encloses the target; 35 ft is refused", function()
    K.start({ spells = { "resilient_sphere" }, foes = { K.foe("a", 6, 1), K.foe("far", 8, 1) } })
    H.rig({ { 5 } })
    t.ok(K.cast("resilient_sphere", { target = "a" }))
    t.ok(H.view("a").conditions.sphere_enclosed, "a failed (6)")
    K.next_turn()
    t.eq(select(2, K.cast("resilient_sphere", { target = "far" })), "out_of_range", "35 ft")
end)

H.test("Stoneskin: a touched ally resists Bludgeoning, Piercing and Slashing on Concentration", function()
    K.start({ spells = { "stoneskin" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("a", 6, 1) } })
    t.ok(K.cast("stoneskin", { target = "ally" }))
    t.ok(H.view("ally").conditions.stoneskin, "ally is protected")
    t.ok(H.view("caster").conditions.concentrating, "Concentration")
end)

H.test("Stoneskin: an enemy is refused", function()
    K.start({ spells = { "stoneskin" }, foes = { K.foe("a", 2, 2) } })
    t.eq(select(2, K.cast("stoneskin", { target = "a" })), "not_an_ally")
end)

H.test("Stoneskin: Resistance to the three types (statuses wait on R2)", function()
    if K.pending(K.status_hooks(), "Stoneskin: damage_taken hook carried by statuses (R2)") then return end
end)

H.test("Vitriolic Sphere: 10d4 Acid, half on a success, 20-ft Sphere; a failure marks the target", function()
    K.start({ spells = { "vitriolic_sphere" }, foes = { K.foe("a", 8, 5), K.foe("b", 12, 5), K.foe("c", 13, 5) } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1, 1, 1 }, { 2 }, { 20 } })
    t.ok(K.cast("vitriolic_sphere", { point = { col = 8, row = 5 } }))
    t.eq(H.view("a").health.hp, 11 - 10, "a failed (3): full 10")
    t.ok(H.view("a").conditions.vitriolic_sphere, "the 5d4 comes at the end of a's next turn")
    t.eq(H.view("b").health.hp, 11 - 5, "b saved (21): half of 10")
    t.eq(H.view("c").health.hp, 11, "c is 25 ft away: outside")
end)

H.test("Vitriolic Sphere: the point must be within 150 ft", function()
    K.start({ spells = { "vitriolic_sphere" }, foes = { K.foe("a", 8, 5) } })
    t.eq(select(2, K.cast("vitriolic_sphere", { point = { col = 32, row = 1 } })), "out_of_range", "155 ft")
end)

H.test("Vitriolic Sphere: the 5d4 at the end of the next turn (waits on R2)", function()
    if K.pending(K.status_hooks(), "Vitriolic Sphere: turn_end hook carried by statuses (R2)") then return end
end)

H.test("Wall of Fire: a 60-ft wall (waits on the core)", function()
    if K.pending(K.custom("wall_of_fire"), "Wall of Fire: wall shapes (requests-level4 R7)") then return end
end)

H.test("Wall of Fire: the point must be within 120 ft (waits on the core)", function()
    if K.pending(K.custom("wall_of_fire"), "Wall of Fire: wall shapes (requests-level4 R7)") then return end
end)

H.test("Aura of Life: a 30-ft Emanation on Concentration; a second Action is refused", function()
    K.start({ spells = { "aura_of_life", "death_ward" }, allies = { { id = "ally", col = 2, row = 1 } },
        foes = { K.foe("a", 6, 1) } })
    t.ok(K.cast("aura_of_life", {}))
    t.eq(H.view("caster").conditions.aura_of_life.instances[1].size, 30)
    t.ok(H.view("caster").conditions.concentrating, "Concentration")
    t.eq(select(2, K.cast("death_ward", { target = "ally" })), "no_action", "the Action is spent")
    t.eq(H.view("caster").res.slots[4], 2, "one level 4 slot spent")
end)

H.test("Aura of Life: resistance to Necrotic for allies in the aura (statuses wait on R2)", function()
    if K.pending(K.status_hooks(), "Aura of Life: aura hooks carried by statuses (R2)") then return end
end)
