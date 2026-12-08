-- Level 6 spells (data/spells/level6.lua, effects rules/spells/level6.lua). Caster: spell attack +6,
-- DC 14, modifier +3, all slots full. Foes are Ogres (AC 11, 68 HP; DEX -1, CON +3, WIS -2) unless
-- named. Rigged dice: a save spell rolls its damage first, then each target's save in target order.
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")
local rules = require("rules")
local zones = require("rules.zones")

t.grid({ cols = 40, rows = 10 })

local function ogres(count)
    local foes = {}
    for index = 1, count do foes[index] = K.foe("o" .. index, 6, 1 + 2 * (index - 1), "ogre") end
    return foes
end

H.test("level6 data: every spell has its fields and something that resolves it", function()
    t.eq(K.check_slice("level6", { "conjure_fey", "contingency", "create_undead",
        "forbiddance", "globe_of_invulnerability", "magic_jar", "move_earth", "planar_ally",
        "programmed_illusion", "true_seeing", "wall_of_ice", "wind_walk" }), {})
end)

H.test("Chain Lightning: 10d8 Lightning to each of four creatures; a failed DEX save takes all", function()
    K.start({ spells = { "chain_lightning" }, foes = ogres(4) })
    H.rig({ { 5, 5, 5, 5, 5, 5, 5, 5, 5, 5 }, { 2 }, { 2 }, { 2 }, { 2 } })
    local ok, events = K.cast("chain_lightning", { targets = { "o1", "o2", "o3", "o4" } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "saving_throw"), 4)
    for _, id in ipairs({ "o1", "o2", "o3", "o4" }) do t.eq(H.view(id).health.hp, 68 - 50) end
end)

H.test("Chain Lightning: a 7th-level slot adds a fifth target; at most four at 6th level", function()
    K.start({ spells = { "chain_lightning" }, foes = { K.foe("o1", 6, 1, "ogre"), K.foe("o2", 6, 3, "ogre"),
        K.foe("o3", 6, 5, "ogre"), K.foe("o4", 6, 7, "ogre"), K.foe("o5", 10, 1, "ogre") } })
    local ok, reason = K.cast("chain_lightning", { targets = { "o1", "o2", "o3", "o4", "o5" } })
    t.eq({ ok, reason }, { false, "too_many_targets" })
    t.eq(H.view("caster").res.action, 1, "nothing spent")
    H.rig({ { 5, 5, 5, 5, 5, 5, 5, 5, 5, 5 }, { 2 }, { 2 }, { 2 }, { 2 }, { 2 } })
    local slotted, events = K.cast("chain_lightning", { targets = { "o1", "o2", "o3", "o4", "o5" }, level = 7 })
    t.ok(slotted, tostring(events))
    t.eq(H.view("o5").health.hp, 68 - 50)
end)

H.test("Chain Lightning: the first target must be within 150 ft", function()
    K.start({ spells = { "chain_lightning" }, foes = { K.foe("far", 32, 1, "ogre") } })
    t.eq(select(2, K.cast("chain_lightning", { targets = { "far" } })), "out_of_range", "155 ft away")
end)

H.test("Chain Lightning: the other bolts reach only targets within 30 ft of the first", function()
    K.start({ spells = { "chain_lightning" }, foes = { K.foe("p1", 6, 1, "ogre"), K.foe("p2", 12, 1, "ogre"),
        K.foe("p3", 20, 1, "ogre") } })
    t.eq(select(2, K.cast("chain_lightning", { targets = { "p1", "p3" } })), "too_far_from_first", "70 ft from p1")
    t.eq(H.view("caster").res.action, 1, "nothing spent")
    H.rig({ { 5, 5, 5, 5, 5, 5, 5, 5, 5, 5 }, { 2 }, { 2 } })
    local ok, events = K.cast("chain_lightning", { targets = { "p1", "p2" } })
    t.ok(ok, tostring(events))
    t.eq(H.view("p2").health.hp, 68 - 50, "6 squares (30 ft) from p1; DEX 2 - 1 fails and takes all 50")
    t.eq(H.view("p3").health.hp, 68, "not chosen")
end)

H.test("Circle of Death: 8d8 Necrotic in a 60-ft Sphere; a Constitution save of 16 halves it", function()
    K.start({ spells = { "circle_of_death" }, foes = { K.foe("centre", 12, 5, "ogre"),
        K.foe("edge", 23, 5, "ogre"), K.foe("outside", 25, 5, "ogre") } })
    H.rig({ { 4, 4, 4, 4, 4, 4, 4, 4 }, { 13 }, { 13 } })
    local ok, events = K.cast("circle_of_death", { point = { col = 12, row = 5 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("centre").health.hp, 68 - 16, "13 + 3 = 16 saves: half of 32")
    t.eq(H.view("edge").health.hp, 68 - 16, "11 squares (55 ft) away, in the Sphere")
    t.eq(H.view("outside").health.hp, 68, "13 squares (65 ft) away")
end)

H.test("Circle of Death: a 7th-level slot adds 2d8; a failed save takes all of it", function()
    K.start({ spells = { "circle_of_death" }, foes = { K.foe("a", 12, 5, "ogre") } })
    H.rig({ { 4, 4, 4, 4, 4, 4, 4, 4, 4, 4 }, { 2 } })
    local ok, events = K.cast("circle_of_death", { point = { col = 12, row = 5 }, level = 7 })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 68 - 40)
end)

H.test("Circle of Death: the point must be within 150 ft; a second cast in one turn is refused", function()
    K.start({ spells = { "circle_of_death" }, foes = { K.foe("a", 12, 5, "ogre") } })
    t.eq(select(2, K.cast("circle_of_death", { point = { col = 32, row = 1 } })), "out_of_range")
    H.rig({ { 4, 4, 4, 4, 4, 4, 4, 4 }, { 2 } })
    t.ok(K.cast("circle_of_death", { point = { col = 12, row = 5 } }))
    t.eq(select(2, K.cast("circle_of_death", { point = { col = 12, row = 5 } })), "no_action", "the Action is spent")
end)

H.test("Disintegrate: 10d6 + 40 Force on a failed Dexterity save", function()
    K.start({ spells = { "disintegrate" }, foes = { K.foe("foe", 6, 1, "ogre") } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1, 1, 1 }, { 2 } })
    local ok, events = K.cast("disintegrate", { target = "foe" })
    t.ok(ok, tostring(events))
    t.eq(H.view("foe").health.hp, 68 - 50, "10 + 40; the save (2 - 1) fails")
end)

H.test("Disintegrate: a 7th-level slot adds 3d6; 65 ft is out of range", function()
    K.start({ spells = { "disintegrate" }, foes = { K.foe("foe", 6, 1, "ogre"), K.foe("far", 14, 1, "ogre") } })
    t.eq(select(2, K.cast("disintegrate", { target = "far" })), "out_of_range")
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1 }, { 2 } })
    t.ok(K.cast("disintegrate", { target = "foe", level = 7 }))
    t.eq(H.view("foe").health.hp, 68 - 53)
end)

H.test("Freezing Sphere: 10d6 Cold in a 60-ft Sphere; a failed Constitution save takes all", function()
    K.start({ spells = { "freezing_sphere" }, foes = { K.foe("a", 12, 5, "ogre"), K.foe("outside", 25, 5, "ogre") } })
    H.rig({ { 4, 4, 4, 4, 4, 4, 4, 4, 4, 4 }, { 2 } })
    local ok, events = K.cast("freezing_sphere", { point = { col = 12, row = 5 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 68 - 40, "2 + 3 fails")
    t.eq(H.view("outside").health.hp, 68, "13 squares away")
end)

H.test("Freezing Sphere: a second cast in one turn is refused and spends nothing", function()
    K.start({ spells = { "freezing_sphere" }, foes = { K.foe("a", 12, 5, "ogre") } })
    H.rig({ { 4, 4, 4, 4, 4, 4, 4, 4, 4, 4 }, { 2 } })
    t.ok(K.cast("freezing_sphere", { point = { col = 12, row = 5 } }))
    t.eq(select(2, K.cast("freezing_sphere", { point = { col = 12, row = 5 } })), "no_action")
    t.eq(H.view("caster").res.slots[6], 1, "one 6th-level slot left")
end)

H.test("Flesh to Stone: a failed Constitution save makes the target Restrained", function()
    K.start({ spells = { "flesh_to_stone" }, foes = { K.foe("a", 6, 1, "ogre") } })
    H.rig({ { 2 } })
    t.ok(K.cast("flesh_to_stone", { target = "a" }))
    t.ok(H.view("a").conditions.restrained, "2 + 3 fails")
end)

H.test("Flesh to Stone: a success leaves the target free; 65 ft is out of range", function()
    K.start({ spells = { "flesh_to_stone" }, foes = { K.foe("a", 6, 1, "ogre"), K.foe("far", 14, 1, "ogre") } })
    t.eq(select(2, K.cast("flesh_to_stone", { target = "far" })), "out_of_range")
    H.rig({ { 18 } })
    t.ok(K.cast("flesh_to_stone", { target = "a" }))
    t.eq(H.view("a").conditions.restrained, nil, "18 + 3 saves")
end)

H.test("Flesh to Stone: three failed saves turn the target to stone", function()
    K.pending(false, "Flesh to Stone: Petrified after three failed saves (requests-level6.md)")
end)

H.test("Freezing Sphere: frozen water and the thrown globe wait on the core", function()
    K.pending(false, "Freezing Sphere: frozen water and the thrown globe (requests-level6.md)")
end)

H.test("Harm: 14d6 Necrotic on a failed Constitution save", function()
    K.start({ spells = { "harm" }, foes = { K.foe("a", 6, 1, "ogre") } })
    H.rig({ { 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3 }, { 2 } })
    t.ok(K.cast("harm", { target = "a" }))
    t.eq(H.view("a").health.hp, 68 - 42)
end)

H.test("Harm: half on a success; 65 ft is out of range", function()
    K.start({ spells = { "harm" }, foes = { K.foe("a", 6, 1, "ogre"), K.foe("far", 14, 1, "ogre") } })
    t.eq(select(2, K.cast("harm", { target = "far" })), "out_of_range")
    H.rig({ { 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3 }, { 14 } })
    t.ok(K.cast("harm", { target = "a" }))
    t.eq(H.view("a").health.hp, 68 - 21)
end)

H.test("Harm: the Hit Point maximum falls by the damage taken", function()
    K.start({ spells = { "harm" }, foes = { K.foe("a", 6, 1, "ogre") } })
    H.rig({ { 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3 }, { 2 } })
    t.ok(K.cast("harm", { target = "a" }))
    t.eq(H.view("a").health.max, 68 - 42, "42 taken")
    t.eq(H.view("a").health.hp, 68 - 42)
end)

H.test("Heal: 70 Hit Points, and Poisoned ends; the cure needs range 60", function()
    if K.pending(K.custom("heal"), "Heal: spell effect code (core runs spell defs, R3)") then return end
    K.start({ spells = { "heal" }, allies = { { id = "ally", col = 2, row = 1 } } })
    H.patch("ally", "health", { hp = 1, max = 200 })
    H.give("ally", "poisoned")
    t.ok(K.cast("heal", { target = "ally" }))
    t.eq(H.view("ally").health.hp, 71)
    t.eq(H.view("ally").conditions.poisoned, nil)
end)

H.test("Heal: a creature 65 ft away is out of range", function()
    if K.pending(K.custom("heal"), "Heal: spell effect code (core runs spell defs, R3)") then return end
    K.start({ spells = { "heal" }, allies = { { id = "ally", col = 14, row = 1 } } })
    t.eq(select(2, K.cast("heal", { target = "ally" })), "out_of_range")
end)

H.test("Irresistible Dance: a failed Wisdom save makes the target Charmed; the save repeats at its turn end", function()
    K.start({ spells = { "irresistible_dance" }, foes = { K.foe("a", 6, 1, "ogre") } })
    H.rig({ { 2 } })
    t.ok(K.cast("irresistible_dance", { target = "a" }))
    t.ok(H.view("a").conditions.charmed, "2 - 2 = 0 fails")
    t.eq(H.view("a").conditions.charmed.instances[1].save.at, "turn_end")
end)

H.test("Irresistible Dance: 35 ft is out of range (30 ft)", function()
    K.start({ spells = { "irresistible_dance" }, foes = { K.foe("a", 8, 1, "ogre") } })
    t.eq(select(2, K.cast("irresistible_dance", { target = "a" })), "out_of_range")
end)

H.test("Mass Suggestion: a failed Wisdom save makes the target Charmed; a success does not", function()
    K.start({ spells = { "mass_suggestion" }, foes = { K.foe("a", 6, 1, "ogre"), K.foe("b", 6, 3, "ogre") } })
    H.rig({ { 2 }, { 18 } })
    t.ok(K.cast("mass_suggestion", { targets = { "a", "b" } }))
    t.ok(H.view("a").conditions.charmed, "2 - 2 = 0 fails")
    t.eq(H.view("b").conditions.charmed, nil, "18 - 2 = 16 saves")
end)

H.test("Mass Suggestion: at most twelve targets", function()
    K.start({ spells = { "mass_suggestion" }, foes = { K.foe("a", 6, 1, "ogre") } })
    local thirteen = {}
    for index = 1, 13 do thirteen[index] = "x" .. index end
    t.eq(select(2, K.cast("mass_suggestion", { targets = thirteen })), "too_many_targets")
end)

H.test("Sunbeam: 6d8 Radiant along a 60-ft Line; a failed Constitution save also Blinds", function()
    K.start({ spells = { "sunbeam" }, foes = { K.foe("a", 6, 1, "ogre"), K.foe("off", 6, 3, "ogre") } })
    H.rig({ { 3, 3, 3, 3, 3, 3 }, { 2 } })
    local ok, events = K.cast("sunbeam", { toward = { col = 6, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 68 - 18, "2 + 3 fails")
    t.ok(H.view("a").conditions.blinded, "Blinded until the caster's next turn")
    t.eq(H.view("off").health.hp, 68, "off the Line")
    K.next_turn()
    t.eq(H.view("a").conditions.blinded, nil, "ends at the start of the caster's next turn")
end)

H.test("Sunbeam: the Line needs a direction", function()
    K.start({ spells = { "sunbeam" }, foes = { K.foe("a", 6, 1, "ogre") } })
    t.eq(select(2, K.cast("sunbeam", {})), "no_toward")
    t.eq(H.view("caster").res.action, 1, "nothing spent")
end)

H.test("Eyebite: a failed Wisdom save puts the chosen effect on the target", function()
    if K.pending(K.custom("eyebite"), "Eyebite: spell effect code (core runs spell defs, R3)") then return end
    K.start({ spells = { "eyebite" }, foes = { K.foe("a", 6, 1, "ogre") } })
    H.rig({ { 2 } })
    t.ok(K.cast("eyebite", { target = "a", mode = "asleep" }))
    t.ok(H.view("a").conditions.unconscious)
end)

H.test("Eyebite: an unknown mode is refused", function()
    if K.pending(K.custom("eyebite"), "Eyebite: spell effect code (core runs spell defs, R3)") then return end
    K.start({ spells = { "eyebite" }, foes = { K.foe("a", 6, 1, "ogre") } })
    t.eq(select(2, K.cast("eyebite", { target = "a", mode = "dancing" })), "no_mode")
end)

H.test("Eyebite: the retargeting Magic action each turn", function()
    K.pending(false, "Eyebite: Magic action to target another creature (requests-level6.md)")
end)

H.test("Create Undead: Ghoul control and the command actions wait on the monster engine", function()
    K.pending(false, "Create Undead: animated creatures (requests-level6.md)")
end)

H.test("Blade Barrier: a creature in the wall makes a Dexterity save when it appears; a failure takes 6d10 Force", function()
    K.start({ spells = { "blade_barrier" }, foes = { K.foe("a", 12, 1, "ogre"), K.foe("off", 12, 5, "ogre") } })
    H.rig({ { 5, 5, 5, 5, 5, 5 }, { 2 } })
    local ok, events = K.cast("blade_barrier", { point = { col = 10, row = 1 }, toward = { col = 20, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 68 - 30, "6 x 5 = 30; DEX 2 - 1 fails")
    t.ok(H.view("caster").conditions.zone_blade_barrier, "the wall is a zone on the caster")
    t.eq(H.view("off").health.hp, 68, "off the wall's line")
end)

H.test("Blade Barrier: entering the wall makes the save, and ending the turn there does not roll again", function()
    K.start({ spells = { "blade_barrier" }, foes = { K.foe("b", 12, 5, "ogre") } })
    t.ok(K.cast("blade_barrier", { point = { col = 10, row = 1 }, toward = { col = 20, row = 1 } }))
    H.activate("b")
    H.rig({ { 5, 5, 5, 5, 5, 5 }, { 15 } })
    local ok, events = rules.apply("b", { kind = "move", path = { { col = 12, row = 4 }, { col = 12, row = 3 },
        { col = 12, row = 2 }, { col = 12, row = 1 } } })
    t.ok(ok, tostring(events))
    t.eq(H.view("b").health.hp, 68 - 15, "30 halved on a success; DEX 15 - 1 saves")
    t.ok(rules.end_turn("b"), "ending the turn inside")
    t.eq(H.left(), 0, "once per turn: no second roll")
end)

H.test("Blade Barrier: the point must be within 90 ft; nothing is spent", function()
    K.start({ spells = { "blade_barrier" }, foes = { K.foe("a", 12, 1, "ogre") } })
    t.eq(select(2, K.cast("blade_barrier", { point = { col = 20, row = 1 }, toward = { col = 30, row = 1 } })),
        "out_of_range", "95 ft away")
    t.eq(H.view("caster").res.action, 1, "nothing spent")
end)

H.test("Blade Barrier: the ringed wall and its Three-Quarters Cover wait on the wall engine", function()
    K.pending(false, "Blade Barrier: ringed wall needs a cast-time form; zone half_cover is not read by grid cover (requests-level6.md)")
end)

H.test("Wall of Ice: a creature in the wall makes a Dexterity save; a failure takes 10d6 Cold", function()
    K.start({ spells = { "wall_of_ice" }, foes = { K.foe("a", 12, 1, "ogre"), K.foe("off", 12, 5, "ogre") } })
    H.rig({ { 4, 4, 4, 4, 4, 4, 4, 4, 4, 4 }, { 2 } })
    local ok, events = K.cast("wall_of_ice", { point = { col = 10, row = 1 }, toward = { col = 20, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 68 - 40, "10 x 4 = 40; DEX 2 - 1 fails")
    t.ok(H.view("caster").conditions.zone_wall_of_ice, "the wall is a zone on the caster")
    t.eq(H.view("off").health.hp, 68, "off the wall's line")
end)

H.test("Wall of Ice: a 7th-level wall deals 2d6 more; 125 ft is out of range", function()
    K.start({ spells = { "wall_of_ice" }, foes = { K.foe("a", 12, 1, "ogre") } })
    t.eq(select(2, K.cast("wall_of_ice", { point = { col = 26, row = 1 }, toward = { col = 30, row = 1 } })),
        "out_of_range", "125 ft away")
    t.eq(H.view("caster").res.action, 1, "nothing spent")
    H.rig({ { 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4 }, { 2 } })
    local ok, events = K.cast("wall_of_ice", { point = { col = 10, row = 1 }, toward = { col = 20, row = 1 },
        level = 7 })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 68 - 48, "12 x 4 = 48")
end)

H.test("Wall of Ice: ten 10-ft panels of AC 12 and 30 HP; a panel immune to Cold, and a breached one is a gap", function()
    K.start({ spells = { "wall_of_ice" } })
    t.ok(K.cast("wall_of_ice", { point = { col = 10, row = 1 }, toward = { col = 20, row = 1 } }))
    local ctx = H.ctx()
    local rec = zones.all(ctx)[1]
    t.eq(#rec.instance.panels, 10, "twenty squares: ten 10-ft panels")
    local first = rec.instance.panels[1].squares[1]
    local last = rec.instance.panels[10].squares[1]
    t.eq(zones.damage_wall(ctx, rec, first, 99, "cold"), 30, "immune to Cold")
    t.eq(zones.damage_wall(ctx, rec, first, 12, "bludgeoning"), 18)
    t.eq(zones.step_cost(H.ctx(), H.view("caster"), first.col, first.row), zones.BLOCKED, "the wall blocks movement")
    t.eq(zones.damage_wall(ctx, rec, first, 18, "bludgeoning"), 0)
    local after = H.ctx()
    t.eq(zones.step_cost(after, H.view("caster"), first.col, first.row), 0, "the breached panel is a gap")
    t.eq(zones.step_cost(after, H.view("caster"), last.col, last.row), zones.BLOCKED, "the other panels stand")
end)

H.test("Wall of Ice: the sheet of frigid air a breached panel leaves waits on the wall engine", function()
    K.pending(false, "Wall of Ice: sheet of frigid air after a breach (requests-level6.md)")
end)

H.test("Wall of Thorns: each creature in the wall makes a Dexterity save; a failure takes 7d8 Piercing", function()
    K.start({ spells = { "wall_of_thorns" }, foes = { K.foe("a", 12, 1, "ogre"), K.foe("off", 12, 5, "ogre") } })
    H.rig({ { 4, 4, 4, 4, 4, 4, 4 }, { 2 } })
    local ok, events = K.cast("wall_of_thorns", { point = { col = 10, row = 1 }, toward = { col = 20, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 68 - 28, "7 x 4 = 28; DEX 2 - 1 fails")
    t.ok(H.view("caster").conditions.zone_wall_of_thorns, "the wall is a zone on the caster")
    t.eq(H.view("off").health.hp, 68, "off the wall's line")
end)

H.test("Wall of Thorns: entering the wall makes a Dexterity save against 7d8 Slashing; a success halves it", function()
    K.start({ spells = { "wall_of_thorns" }, foes = { K.foe("b", 12, 5, "ogre") } })
    t.ok(K.cast("wall_of_thorns", { point = { col = 10, row = 1 }, toward = { col = 20, row = 1 } }))
    H.activate("b")
    H.rig({ { 3, 3, 3, 3, 3, 3, 3 }, { 15 } })
    local ok, events = rules.apply("b", { kind = "move", path = { { col = 12, row = 4 }, { col = 12, row = 3 },
        { col = 12, row = 2 }, { col = 12, row = 1 } } })
    t.ok(ok, tostring(events))
    t.eq(H.view("b").health.hp, 68 - 10, "7 x 3 = 21 halved on a success; DEX 15 - 1 saves")
    t.eq(H.left(), 0)
end)

H.test("Wall of Thorns: the point must be within 120 ft; nothing is spent", function()
    K.start({ spells = { "wall_of_thorns" }, foes = { K.foe("a", 12, 1, "ogre") } })
    t.eq(select(2, K.cast("wall_of_thorns", { point = { col = 26, row = 1 }, toward = { col = 30, row = 1 } })),
        "out_of_range", "125 ft away")
    t.eq(H.view("caster").res.action, 1, "nothing spent")
end)

H.test("Wall of Thorns: the movement cost of 4 ft per foot and the line-of-sight block wait on the wall engine", function()
    K.pending(false, "Wall of Thorns: 4 ft per foot movement cost (step_cost adds a fixed extra only) and the sight block (sight.lua does not read blocks_sight) (requests-level6.md)")
end)

H.test("Conjure Fey: the spirit and its bonus-action teleport wait on the summon engine", function()
    K.pending(false, "Conjure Fey: spirit engine (requests-level6.md)")
end)

H.test("Planar Ally: the service and its payment wait on the summon engine", function()
    K.pending(false, "Planar Ally: summoned service (requests-level6.md)")
end)

H.test("Contingency: the contingent spell and its trigger wait on the core", function()
    K.pending(false, "Contingency: contingent spell trigger (requests-level6.md)")
end)

H.test("Forbiddance: the travel ward and its damage on entry wait on the core", function()
    K.pending(false, "Forbiddance: ward and entry damage (requests-level6.md)")
end)

H.test("Globe of Invulnerability: blocking lower spells waits on the core", function()
    K.pending(false, "Globe of Invulnerability: spell blocking (requests-level6.md)")
end)

H.test("Magic Jar: the body possession waits on the core", function()
    K.pending(false, "Magic Jar: soul possession (requests-level6.md)")
end)

H.test("Move Earth: the terrain changes wait on the terrain engine", function()
    K.pending(false, "Move Earth: terrain reshaping (requests-level6.md)")
end)

H.test("Programmed Illusion: the scripted trigger waits on the core", function()
    K.pending(false, "Programmed Illusion: scripted trigger (requests-level6.md)")
end)

H.test("True Seeing: Truesight needs a status the conditions do not have", function()
    K.pending(false, "True Seeing: Truesight status (requests-level6.md)")
end)

H.test("Wind Walk: cloud form and its Fly Speed wait on the core", function()
    K.pending(false, "Wind Walk: cloud form (requests-level6.md)")
end)
