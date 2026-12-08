-- Level 3, A to L (data/spells/level3_a_l.lua, effects rules/spells/level3_a_l.lua). Caster: spell
-- attack +6, DC 14, modifier +3, level 5, three slots of level 3. Foes: Bandits (AC 12, 11 HP, DEX
-- +1, WIS +0, CON +1) unless named; Ogres (68 HP) where the damage has to show.
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")

t.grid({ cols = 40, rows = 10 })

H.test("level3_a_l data: every spell has its fields and something that resolves it", function()
    t.eq(K.check_slice("level3_a_l", {}), {})
end)

-- Fireball (p. 131): 20-ft-radius Sphere; DEX save, 8d6 Fire, half on a success; 150 ft range.
H.test("Fireball: 8d6 rolled once; a failed save takes all, a saved creature half, 25 ft away none", function()
    K.start({ spells = { "fireball" }, foes = { K.foe("a", 10, 1, "ogre"), K.foe("b", 14, 1, "ogre"),
        K.foe("c", 15, 1, "ogre") } })
    H.rig({ { 2, 2, 2, 2, 2, 2, 2, 2 }, { 1 }, { 20 } })
    local ok, events = K.cast("fireball", { point = { col = 10, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 68 - 16, "a failed the save: 16 in full")
    t.eq(H.view("b").health.hp, 68 - 8, "b saved: half of 16")
    t.eq(H.view("c").health.hp, 68, "c is 5 squares out: no damage")
    t.eq(H.view("caster").res.slots[3], 2, "a 3rd-level slot is spent")
end)

H.test("Fireball at 4th level: 9d6; a failed save takes all of it and spends a 4th-level slot", function()
    K.start({ spells = { "fireball" }, foes = { K.foe("a", 10, 1, "ogre") } })
    H.rig({ { 2, 2, 2, 2, 2, 2, 2, 2, 2 }, { 1 } })
    t.ok(K.cast("fireball", { point = { col = 10, row = 1 }, level = 4 }))
    t.eq(H.view("a").health.hp, 68 - 18, "9 x 2")
    t.eq(H.view("caster").res.slots[4], 2)
end)

H.test("Fireball: a 2nd-level slot cannot cast a 3rd-level spell; nothing is spent", function()
    K.start({ spells = { "fireball" }, foes = { K.foe("a", 10, 1, "ogre") } })
    t.eq(select(2, K.cast("fireball", { point = { col = 10, row = 1 }, level = 2 })), "no_slot")
    t.eq(H.view("caster").res.slots[2], 3)
end)

H.test("Fireball: a point 155 ft away is out of range; nothing is spent", function()
    K.start({ spells = { "fireball" }, foes = { K.foe("far", 32, 1, "ogre") } })
    t.eq(select(2, K.cast("fireball", { point = { col = 32, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.slots[3], 3)
end)

-- Lightning Bolt (p. 144): 100-ft Line, 5 ft wide, from the caster; DEX save, 8d6, half.
H.test("Lightning Bolt: 8d6 to each creature in the Line; a creature off its axis is spared", function()
    K.start({ spells = { "lightning_bolt" }, foes = { K.foe("a", 5, 1, "ogre"), K.foe("b", 5, 3, "ogre"),
        K.foe("c", 25, 1, "ogre") } })
    H.rig({ { 3, 3, 3, 3, 3, 3, 3, 3 }, { 1 } })
    local ok, events = K.cast("lightning_bolt", { toward = { col = 21, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 68 - 24, "a failed: 8 x 3")
    t.eq(H.view("b").health.hp, 68, "b is two squares off the axis")
    t.eq(H.view("c").health.hp, 68, "c is beyond 100 ft")
end)

H.test("Lightning Bolt at 4th level: 9d6 to the creature in the Line", function()
    K.start({ spells = { "lightning_bolt" }, foes = { K.foe("a", 5, 1, "ogre") } })
    H.rig({ { 3, 3, 3, 3, 3, 3, 3, 3, 3 }, { 1 } })
    t.ok(K.cast("lightning_bolt", { toward = { col = 21, row = 1 }, level = 4 }))
    t.eq(H.view("a").health.hp, 68 - 27, "9 x 3")
end)

H.test("Lightning Bolt: it needs a direction; nothing is spent", function()
    K.start({ spells = { "lightning_bolt" }, foes = { K.foe("a", 5, 1) } })
    t.eq(select(2, K.cast("lightning_bolt", {})), "no_toward")
    t.eq(H.view("caster").res.slots[3], 3)
end)

-- Call Lightning (p. 114): concentration; a 5-ft Sphere at the point, DEX save, 3d10 Lightning, half.
H.test("Call Lightning: 3d10 at the point; a foe 5 ft away saves for half, one 10 ft away is spared", function()
    K.start({ spells = { "call_lightning" }, foes = { K.foe("a", 10, 1, "ogre"), K.foe("b", 11, 1, "ogre"),
        K.foe("c", 12, 1, "ogre") } })
    H.rig({ { 10, 10, 10 }, { 1 }, { 20 } })
    local ok, events = K.cast("call_lightning", { point = { col = 10, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 68 - 30, "a failed: 30 in full")
    t.eq(H.view("b").health.hp, 68 - 15, "b saved: half of 30")
    t.eq(H.view("c").health.hp, 68, "c is 10 ft from the point")
    t.ok(H.view("caster").conditions.concentrating, "the storm needs Concentration")
end)

H.test("Call Lightning at 4th level: 4d10 at the point", function()
    K.start({ spells = { "call_lightning" }, foes = { K.foe("a", 10, 1, "ogre") } })
    H.rig({ { 10, 10, 10, 10 }, { 1 } })
    t.ok(K.cast("call_lightning", { point = { col = 10, row = 1 }, level = 4 }))
    t.eq(H.view("a").health.hp, 68 - 40, "4 x 10 in full")
end)

H.test("Call Lightning: a point 125 ft away is out of range", function()
    K.start({ spells = { "call_lightning" }, foes = { K.foe("far", 26, 1) } })
    t.eq(select(2, K.cast("call_lightning", { point = { col = 26, row = 1 } })), "out_of_range")
end)

-- Fear (p. 130): 30-ft Cone from the caster; WIS save or Frightened; Concentration.
H.test("Fear: a WIS save fails inside the 30-ft Cone and the foe is Frightened of the caster", function()
    K.start({ spells = { "fear" }, foes = { K.foe("a", 4, 1), K.foe("b", 8, 1) } })
    H.rig({ { 1 } })
    local ok, events = K.cast("fear", { toward = { col = 7, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "saving_throw"), 1, "b, 35 ft away, is not in the Cone")
    t.ok(H.view("a").conditions.frightened, "a failed")
    t.eq(H.view("a").conditions.frightened.instances[1].source, "caster")
    t.eq(H.view("b").conditions.frightened, nil)
end)

H.test("Fear: a successful WIS save leaves the foe unafraid", function()
    K.start({ spells = { "fear" }, foes = { K.foe("a", 4, 1) } })
    H.rig({ { 20 } })
    t.ok(K.cast("fear", { toward = { col = 7, row = 1 } }))
    t.eq(H.view("a").conditions.frightened, nil)
end)

H.test("Fear: ending Concentration ends the Frightened condition", function()
    K.start({ spells = { "fear" }, foes = { K.foe("a", 4, 1) } })
    H.rig({ { 1 } })
    t.ok(K.cast("fear", { toward = { col = 7, row = 1 } }))
    require("rules.concentration").stop(H.ctx(), H.view("caster"), "test")
    t.eq(H.view("a").conditions.frightened, nil)
end)

-- The end-of-turn repeat save runs only without line of sight to the caster (requests-level3_a_l.md 8).
H.test("Fear: with line of sight the foe makes no repeat save at the end of its turn", function()
    K.start({ spells = { "fear" }, foes = { K.foe("a", 4, 1) } })
    H.rig({ { 1 } })
    t.ok(K.cast("fear", { toward = { col = 7, row = 1 } }))
    H.rig({ { 20 } })
    H.activate("a")
    require("rules").end_turn("a")
    t.ok(H.view("a").conditions.frightened, "it stays Frightened")
    t.eq(H.left(), 1, "no die was rolled")
end)

H.test("Fear: without line of sight the foe repeats its save at the end of its turn; a success ends it", function()
    K.start({ spells = { "fear" }, foes = { K.foe("a", 4, 1) } })
    H.rig({ { 1 } })
    t.ok(K.cast("fear", { toward = { col = 7, row = 1 } }))
    H.grid({ line_of_sight = function() return false end })
    H.rig({ { 20 } })
    H.activate("a")
    require("rules").end_turn("a")
    t.eq(H.view("a").conditions.frightened, nil, "the repeat save succeeded")
end)

H.test("Fear: without line of sight a failed repeat save keeps the foe Frightened", function()
    K.start({ spells = { "fear" }, foes = { K.foe("a", 4, 1) } })
    H.rig({ { 1 } })
    t.ok(K.cast("fear", { toward = { col = 7, row = 1 } }))
    H.grid({ line_of_sight = function() return false end })
    H.rig({ { 1 } })
    H.activate("a")
    require("rules").end_turn("a")
    t.ok(H.view("a").conditions.frightened, "1 fails the repeat save")
end)

-- Hypnotic Pattern (p. 141): 120 ft; 30-ft Cube; WIS save, Charmed and Incapacitated; Concentration.
H.test("Hypnotic Pattern: a point 125 ft away is out of range; nothing is spent", function()
    K.start({ spells = { "hypnotic_pattern" }, foes = { K.foe("far", 26, 1) } })
    t.eq(select(2, K.cast("hypnotic_pattern", { point = { col = 26, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.slots[3], 3)
end)

-- The Cube is placed at a point: its origin is the centre of its bottom face, so a 30-ft Cube at
-- (10, 1) covers columns 8 to 13 and rows 0 to 4 (rules/area.lua).
H.test("Hypnotic Pattern: a failed WIS save in the Cube is Charmed and Incapacitated; outside is spared", function()
    K.start({ spells = { "hypnotic_pattern" }, foes = { K.foe("a", 9, 1), K.foe("b", 14, 1) } })
    H.rig({ { 1 } })
    local ok, events = K.cast("hypnotic_pattern", { point = { col = 10, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "saving_throw"), 1, "b, outside the Cube, makes no save")
    t.ok(H.view("a").conditions.charmed, "a failed: Charmed")
    t.ok(H.view("a").conditions.incapacitated, "Charmed creatures are Incapacitated")
    t.eq(H.view("b").conditions.charmed, nil)
    t.ok(H.view("caster").conditions.concentrating, "Concentration on the pattern")
end)

H.test("Hypnotic Pattern: a successful WIS save leaves the foe unaffected", function()
    K.start({ spells = { "hypnotic_pattern" }, foes = { K.foe("a", 9, 1) } })
    H.rig({ { 20 } })
    t.ok(K.cast("hypnotic_pattern", { point = { col = 10, row = 1 } }))
    t.eq(H.view("a").conditions.charmed, nil)
end)

-- Haste (p. 139): a willing creature within 30 ft; Concentration. Speed x2, Advantage on DEX saves.
H.test("Haste: the ally has the Haste status on Concentration", function()
    K.start({ spells = { "haste" }, allies = { { id = "ally", col = 3, row = 1 } }, foes = { K.foe("foe", 2, 1) } })
    t.ok(K.cast("haste", { target = "ally" }))
    t.ok(H.view("ally").conditions.hasted, "the ally is hasted")
    t.ok(H.view("caster").conditions.concentrating, "Concentration on Haste")
    -- The Speed hook runs for Stats features only, not for a status (requests-level3_a_l.md 3).
    local speed = require("rules.features").speed(H.view("ally"), 30)
    if K.pending(speed == 60, "Haste: doubled Speed for the status (speed hook for statuses) and the extra action (requests 3)") then return end
    t.eq(speed, 60)
end)

H.test("Haste: the ally has Advantage on Dexterity saves while hasted", function()
    K.start({ spells = { "haste" }, allies = { { id = "ally", col = 3, row = 1 } }, foes = { K.foe("foe", 2, 1) } })
    t.ok(K.cast("haste", { target = "ally" }))
    H.rig({ { 5, 18 } })
    local result = require("rules.saves").roll(H.ctx(), H.view("ally"), "dex", 10)
    t.eq(result.kept, 18, "Advantage: the higher d20")
    t.ok(result.advantage[1] == "hasted", "the status gives it")
end)

H.test("Haste: +2 AC: a hit must reach AC + 2; a Critical Hit still hits", function()
    K.start({ spells = { "haste" }, allies = { { id = "ally", col = 3, row = 1 } }, foes = { K.foe("foe", 2, 1) } })
    t.ok(K.cast("haste", { target = "ally" }))
    local features = require("rules.features")
    local foe, ally = H.view("foe"), H.view("ally")
    local function attack_hit(total, critical)
        return features.run("attack_hit", H.ctx(), { attacker = foe, target = ally, total = total,
            ac = 14, natural = 12, hit = true, critical = critical, extra_damage = {}, after_damage = {} },
            { foe, ally }).hit
    end
    t.eq(attack_hit(15, false), false, "15 reaches AC 14 but not AC 16")
    t.eq(attack_hit(16, false), true, "16 reaches AC 16")
    t.eq(attack_hit(10, true), true, "a Critical Hit still hits")
end)

H.test("Haste: a foe is refused; an ally 35 ft away is out of range", function()
    K.start({ spells = { "haste" }, allies = { { id = "far", col = 8, row = 1 } }, foes = { K.foe("foe", 2, 1) } })
    t.eq(select(2, K.cast("haste", { target = "foe" })), "not_an_ally")
    t.eq(select(2, K.cast("haste", { target = "far" })), "out_of_range")
end)

-- Beacon of Hope (p. 112): up to any number of creatures within 30 ft (capped at six); Concentration.
H.test("Beacon of Hope: each chosen creature has the status on Concentration", function()
    K.start({ spells = { "beacon_of_hope" }, allies = { { id = "b1", col = 2, row = 1 }, { id = "b2", col = 3, row = 1 } },
        foes = { K.foe("foe", 8, 1) } })
    t.ok(K.cast("beacon_of_hope", { targets = { "b1", "b2" } }))
    t.ok(H.view("b1").conditions.beacon_of_hope)
    t.ok(H.view("b2").conditions.beacon_of_hope)
end)

H.test("Beacon of Hope: a chosen creature has Advantage on Wisdom saves", function()
    K.start({ spells = { "beacon_of_hope" }, allies = { { id = "b1", col = 2, row = 1 } }, foes = { K.foe("foe", 8, 1) } })
    t.ok(K.cast("beacon_of_hope", { targets = { "b1" } }))
    H.rig({ { 5, 18 } })
    local result = require("rules.saves").roll(H.ctx(), H.view("b1"), "wis", 10)
    t.eq(result.kept, 18, "Advantage: the higher d20")
    t.ok(result.advantage[1] == "beacon_of_hope", "the status gives it")
end)

H.test("Beacon of Hope: a foe is refused; a seventh creature is too many", function()
    K.start({ spells = { "beacon_of_hope" }, allies = { { id = "b1", col = 2, row = 1 } }, foes = { K.foe("foe", 3, 1) } })
    t.eq(select(2, K.cast("beacon_of_hope", { targets = { "foe" } })), "not_an_ally")
    t.eq(select(2, K.cast("beacon_of_hope", { targets = { "b1", "b1", "b1", "b1", "b1", "b1", "b1" } })),
        "too_many_targets")
end)

-- Fly (p. 133): touch; Concentration; Fly Speed 60 ft (flight: requested).
H.test("Fly: the touched ally has the flying status on Concentration", function()
    K.start({ spells = { "fly" }, allies = { { id = "near", col = 2, row = 1 } }, foes = { K.foe("foe", 8, 1) } })
    t.ok(K.cast("fly", { target = "near" }))
    t.ok(H.view("near").conditions.flying, "the ally flies")
    t.ok(H.view("caster").conditions.concentrating)
    if K.pending(false, "Fly: Fly Speed 60 ft, hover and the fall when it ends (movement: requests-level3_a_l.md 4)") then return end
end)

H.test("Fly: touch range is 5 ft; a creature 10 ft away is out of reach", function()
    K.start({ spells = { "fly" }, allies = { { id = "far", col = 3, row = 1 } }, foes = { K.foe("foe", 8, 1) } })
    t.eq(select(2, K.cast("fly", { target = "far" })), "out_of_range")
end)

H.test("Fly: one creature at 3rd level, two at 4th; the 3rd-level cast of two is refused", function()
    K.start({ spells = { "fly" }, allies = { { id = "near", col = 2, row = 1 }, { id = "near2", col = 2, row = 2 } },
        foes = { K.foe("foe", 8, 1) } })
    t.eq(select(2, K.cast("fly", { targets = { "near", "near2" } })), "too_many_targets")
    t.ok(K.cast("fly", { targets = { "near", "near2" }, level = 4 }))
    t.ok(H.view("near").conditions.flying and H.view("near2").conditions.flying)
    t.eq(H.view("caster").res.slots[4], 2)
end)

-- Gaseous Form (p. 134): touch, willing; Concentration; resistances and Advantage on STR, DEX, CON saves.
H.test("Gaseous Form: the willing ally is gaseous on Concentration; a foe is refused", function()
    K.start({ spells = { "gaseous_form" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 2, 2) } })
    t.eq(select(2, K.cast("gaseous_form", { target = "foe" })), "not_an_ally")
    t.ok(K.cast("gaseous_form", { target = "ally" }))
    t.ok(H.view("ally").conditions.gaseous_form, "the ally is in gaseous form")
end)

H.test("Gaseous Form: the form has Advantage on Dexterity saves", function()
    K.start({ spells = { "gaseous_form" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 8, 1) } })
    t.ok(K.cast("gaseous_form", { target = "ally" }))
    H.rig({ { 5, 18 } })
    local result = require("rules.saves").roll(H.ctx(), H.view("ally"), "dex", 10)
    t.eq(result.kept, 18, "Advantage: the higher d20")
    if K.pending(false, "Gaseous Form: the limits (no attacks or spells) and Fly Speed 10 ft (movement and speed hooks: requests 5)") then return end
end)

H.test("Gaseous Form: Resistance to Bludgeoning, Piercing and Slashing halves that damage; Fire is not", function()
    K.start({ spells = { "gaseous_form" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 8, 1) } })
    t.ok(K.cast("gaseous_form", { target = "ally" }))
    H.patch("ally", "health", { hp = 20 })
    local spells = require("rules.spells")
    H.rig({ { 8 } })
    spells.deal(H.ctx(), H.view("caster"), H.view("ally"), "gaseous_form", { { dice = { 1, 8 }, type = "slashing" } }, {})
    t.eq(H.view("ally").health.hp, 20 - 4, "8 Slashing halved to 4")
    H.rig({ { 8 } })
    spells.deal(H.ctx(), H.view("caster"), H.view("ally"), "gaseous_form", { { dice = { 1, 8 }, type = "fire" } }, {})
    t.eq(H.view("ally").health.hp, 20 - 4 - 8, "8 Fire is not resisted")
end)

H.test("Gaseous Form at 4th level: a second willing creature is gaseous too", function()
    K.start({ spells = { "gaseous_form" }, allies = { { id = "ally", col = 2, row = 1 }, { id = "ally2", col = 2, row = 2 } },
        foes = { K.foe("foe", 8, 1) } })
    t.ok(K.cast("gaseous_form", { targets = { "ally", "ally2" }, level = 4 }))
    t.ok(H.view("ally").conditions.gaseous_form and H.view("ally2").conditions.gaseous_form)
end)

-- Blink (p. 113): the caster vanishes to the Ethereal Plane on a 4-6 at each end of its turns.
H.test("Blink: the caster is Blinking for 10 rounds, not Concentration", function()
    K.start({ spells = { "blink" } })
    t.ok(K.cast("blink"))
    t.ok(H.view("caster").conditions.blinking)
    t.eq(H.view("caster").conditions.concentrating, nil)
    if K.pending(false, "Blink: the 4-6 roll at the end of the caster's turn sends it to the Ethereal Plane (no plane state in the core: requests 11)") then return end
end)

H.test("Blink: a second cast the same turn is refused; the action is spent", function()
    K.start({ spells = { "blink" } })
    t.ok(K.cast("blink"))
    t.eq(select(2, K.cast("blink")), "no_action", "the action is spent before the slot rule is asked")
end)

-- Bestow Curse (p. 112): touch; Wisdom save; the curse; Concentration.
H.test("Bestow Curse: a failed Wisdom save puts the chosen curse on the foe", function()
    K.start({ spells = { "bestow_curse" }, foes = { K.foe("foe", 2, 1) } })
    H.rig({ { 1 } })
    t.ok(K.cast("bestow_curse", { target = "foe", curse = "ability", ability = "str" }))
    t.eq(H.view("foe").conditions.cursed.instances[1].ability, "str")
end)

H.test("Bestow Curse: a successful Wisdom save leaves the foe uncursed", function()
    K.start({ spells = { "bestow_curse" }, foes = { K.foe("foe", 2, 1) } })
    H.rig({ { 20 } })
    t.ok(K.cast("bestow_curse", { target = "foe", curse = "necrotic" }))
    t.eq(H.view("foe").conditions.cursed, nil)
end)

H.test("Bestow Curse: touch range; a foe 10 ft away is out of reach", function()
    K.start({ spells = { "bestow_curse" }, foes = { K.foe("foe", 3, 1) } })
    t.eq(select(2, K.cast("bestow_curse", { target = "foe", curse = "necrotic" })), "out_of_range")
end)

H.test("Bestow Curse: the necrotic curse adds 1d8 Necrotic to each hit the caster makes on the foe", function()
    K.start({ spells = { "bestow_curse" }, foes = { K.foe("foe", 2, 1) } })
    H.rig({ { 1 } })
    t.ok(K.cast("bestow_curse", { target = "foe", curse = "necrotic" }))
    K.next_turn()
    H.rig({ { 15 }, { 2 }, { 5 } })
    local ok, events = require("rules").apply("caster", { kind = "attack", weapon = "dagger", target = "foe" })
    t.ok(ok, tostring(events))
    local parts = H.named(events, "damage")[1].parts
    t.eq({ parts[#parts].type, parts[#parts].total }, { "necrotic", 5 }, "the extra 1d8 Necrotic")
end)

H.test("Bestow Curse: the Dodge curse makes the foe take the Dodge action at the start of its turn", function()
    K.start({ spells = { "bestow_curse" }, foes = { K.foe("foe", 2, 1) } })
    H.rig({ { 1 } })
    t.ok(K.cast("bestow_curse", { target = "foe", curse = "dodge_each_turn" }))
    require("rules").end_turn("caster")
    t.ok(H.view("foe").conditions.dodging, "the foe dodges")
    t.eq(H.view("foe").res.action, 0, "the Dodge used its action")
end)

-- Conjure Animals (p. 117): 60 ft; Concentration; a pack that hits 3d10 Slashing (requested hooks).
H.test("Conjure Animals: the pack appears at the point on Concentration; no damage on the cast", function()
    K.start({ spells = { "conjure_animals" } })
    t.ok(K.cast("conjure_animals", { point = { col = 5, row = 1 } }))
    t.ok(H.view("caster").conditions.conjured_animals)
    t.eq(H.view("caster").conditions.conjured_animals.instances[1].parts[1].dice, { 3, 10 }, "3d10 Slashing")
    t.ok(H.view("caster").conditions.concentrating)
end)

H.test("Conjure Animals at 4th level: the pack's damage is 4d10", function()
    K.start({ spells = { "conjure_animals" } })
    t.ok(K.cast("conjure_animals", { point = { col = 5, row = 1 }, level = 4 }))
    t.eq(H.view("caster").conditions.conjured_animals.instances[1].parts[1].dice, { 4, 10 })
end)

H.test("Conjure Animals: a point 65 ft away is out of range", function()
    K.start({ spells = { "conjure_animals" } })
    t.eq(select(2, K.cast("conjure_animals", { point = { col = 14, row = 1 } })), "out_of_range")
end)

-- Counterspell (p. 120): a Reaction; the creature casting makes a CON save or its spell is wasted.
H.test("Counterspell: it is a Reaction, never a Magic action", function()
    K.start({ spells = { "counterspell" }, foes = { K.foe("foe", 3, 1) } })
    t.eq(select(2, K.cast("counterspell", { target = "foe" })), "reaction_spell")
    t.eq(H.view("caster").res.slots[3], 3)
end)

local function counterspell_mage()
    K.start({ spells = { "magic_missile" }, foes = { K.foe("mage", 6, 1) } })
    local state = require("rules.state")
    local mage = H.view("mage")
    mage.stats.spellcasting = { ability = "int", modifier = 3, attack = 6, dc = 14, cantrips = {},
        prepared = { "counterspell" }, slots_max = { 4, 3, 3 } }
    state.put(mage, "stats")
    mage.res.slots = { 4, 3, 3 }
    state.put(mage, "res")
end

H.test("Counterspell: it is offered to the other side, which chooses; declined, the spell goes on and nothing is spent", function()
    counterspell_mage()
    H.constant(2)
    local ok, events = K.cast("magic_missile", { targets = { "mage", "mage", "mage" } })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "reaction_offer")[1].reactor, "mage")
    t.eq(H.view("mage").health.hp, 11, "the cast waits for the answer")
    local pending = require("rules").pending()
    t.eq(pending.reactor, "mage")
    t.eq(pending.kind, "reaction")
    t.ok(require("rules").apply("mage", { kind = "decline" }))
    t.ok(H.view("mage").health.hp < 11, "the darts landed")
    t.eq(H.view("mage").res.slots[3], 3)
    t.eq(H.view("mage").res.reaction, 1)
end)

H.test("Counterspell: accepted, a failed CON save wastes the casting creature's spell; its slot is kept", function()
    counterspell_mage()
    t.ok(K.cast("magic_missile", { targets = { "mage", "mage", "mage" } }))
    H.rig({ { 1 } })
    local ok, events = require("rules").apply("mage", { kind = "cast", spell = "counterspell", level = 3 })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "spell_countered")[1].by, "mage")
    t.eq(H.view("mage").health.hp, 11, "the darts did nothing")
    t.eq(H.view("caster").res.slots[1], 4, "the slot is not expended")
    t.eq(H.view("caster").res.action, 0, "its action is")
    t.eq(H.view("mage").res.slots[3], 2)
    t.eq(H.view("mage").res.reaction, 0)
end)

-- Dispel Magic (p. 124): 120 ft; a level 3 or lower ongoing spell ends; a higher one needs a check.
H.test("Dispel Magic: a 3rd-level spell on the target ends", function()
    K.start({ spells = { "dispel_magic" }, allies = { { id = "ally", col = 2, row = 1 } } })
    H.give("ally", "hasted", { source = "caster", spell = "haste" })
    t.ok(K.cast("dispel_magic", { target = "ally" }))
    t.eq(H.view("ally").conditions.hasted, nil)
end)

-- The check is an Intelligence check (+3) against DC 10 + 4 = 14 for a 4th-level spell.
H.test("Dispel Magic: a 4th-level spell needs the check (DC 14): a 1 fails, a 20 ends it", function()
    K.start({ spells = { "dispel_magic" }, allies = { { id = "ally", col = 2, row = 1 } } })
    H.give("ally", "stoneskin", { source = "caster", spell = "stoneskin" })
    H.rig({ { 1 }, { 20 } })
    t.ok(K.cast("dispel_magic", { target = "ally" }))
    t.ok(H.view("ally").conditions.stoneskin, "1 + 3 misses DC 14: the spell stays")
    K.next_turn()
    t.ok(K.cast("dispel_magic", { target = "ally" }))
    t.eq(H.view("ally").conditions.stoneskin, nil, "20 + 3 meets DC 14: the spell ends")
end)

H.test("Dispel Magic: a target 125 ft away is out of range", function()
    K.start({ spells = { "dispel_magic" }, foes = { K.foe("far", 26, 1) } })
    t.eq(select(2, K.cast("dispel_magic", { target = "far" })), "out_of_range")
end)
