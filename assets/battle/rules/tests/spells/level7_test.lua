-- Level 7 spells (data/spells/level7.lua). Caster: spell attack +6, DC 14, modifier +3, full slots
-- (two 7th-level slots, one 8th, one 9th). Foes are Ogres (68 HP) so one hit does not kill them.
-- Finger of Death (with its Zombie), Conjure Celestial (Searing Light), Divine Word (with its
-- banishment), Fire Storm and Delayed Blast Fireball run now; the others PENDING until their core
-- hooks exist (requests-level7.md, L7-1 ... L7-14).
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")

t.grid({ cols = 40, rows = 10 })

H.test("level7 data: every spell has its fields and something that resolves it", function()
    local waiting = { "etherealness", "forcecage", "plane_shift", "prismatic_spray",
        "project_image", "reverse_gravity", "symbol", "teleport" }
    t.eq(K.check_slice("level7", waiting), {})
end)

H.test("Finger of Death: a failed Constitution save takes 7d8 + 30 Necrotic (37 with all 1s)", function()
    K.start({ spells = { "finger_of_death" }, foes = { K.foe("foe", 5, 1, "ogre") } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1 }, { 2 } })
    local ok, events = K.cast("finger_of_death", { target = "foe" })
    t.ok(ok, tostring(events))
    t.eq(H.view("foe").health.hp, 68 - 37)
    t.eq(H.view("caster").res.slots[7], 1, "one of the two 7th-level slots is spent")
end)

H.test("Finger of Death: a successful save takes half (37 halved to 18)", function()
    K.start({ spells = { "finger_of_death" }, foes = { K.foe("foe", 5, 1, "ogre") } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1 }, { 20 } })
    t.ok(K.cast("finger_of_death", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 68 - 18)
end)

H.test("Finger of Death: range 60 ft; a foe 65 ft away is refused and nothing is spent", function()
    K.start({ spells = { "finger_of_death" }, foes = { K.foe("far", 14, 1, "ogre") } })
    t.eq(select(2, K.cast("finger_of_death", { target = "far" })), "out_of_range")
    t.eq(H.view("caster").res.action, 1)
    t.eq(H.view("caster").res.slots[7], 2)
end)

H.test("Finger of Death: an ally is not a target", function()
    K.start({ spells = { "finger_of_death" }, foes = { K.foe("foe", 5, 1, "ogre") }, allies = { { id = "ally", col = 2, row = 1 } } })
    t.eq(select(2, K.cast("finger_of_death", { target = "ally" })), "invalid_target")
    t.eq(H.view("caster").res.slots[7], 2, "nothing spent")
end)

H.test("Finger of Death: a slain Humanoid rises as a Zombie at the start of the caster's next turn", function()
    K.start({ spells = { "finger_of_death" }, foes = { K.foe("foe", 5, 1) } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1 }, { 2 } })
    t.ok(K.cast("finger_of_death", { target = "foe" }))
    t.ok(H.view("foe").conditions.dead, "37 damage kills the 11-HP bandit")
    t.eq(#require("rules.summons").of(H.ctx(), H.view("caster"), "finger_of_death"), 0, "not yet: next turn")
    K.next_turn()
    local made = require("rules.summons").of(H.ctx(), H.view("caster"), "finger_of_death")
    t.eq(#made, 1, "one Zombie")
    t.eq(made[1].info.kind, "zombie")
end)

H.test("Finger of Death: a slain Giant does not rise", function()
    K.start({ spells = { "finger_of_death" }, foes = { K.foe("foe", 5, 1, "ogre") } })
    H.patch("foe", "health", { hp = 20 })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1 }, { 2 } })
    t.ok(K.cast("finger_of_death", { target = "foe" }))
    t.ok(H.view("foe").conditions.dead)
    K.next_turn()
    t.eq(#require("rules.summons").of(H.ctx(), H.view("caster"), "finger_of_death"), 0)
end)

H.test("Finger of Death: a second cast on a later turn spends the second 7th-level slot, not the 8th", function()
    K.start({ spells = { "finger_of_death" }, foes = { K.foe("foe", 5, 1, "ogre") } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1 }, { 20 } })
    t.ok(K.cast("finger_of_death", { target = "foe" }))
    K.next_turn()
    H.rig({ { 1, 1, 1, 1, 1, 1, 1 }, { 20 } })
    t.ok(K.cast("finger_of_death", { target = "foe" }))
    t.eq(H.view("caster").res.slots[7], 0)
    t.eq(H.view("caster").res.slots[8], 1, "the 8th-level slot is kept while a 7th-level slot is left")
end)

H.test("Conjure Celestial: Searing Light, 6d12 Radiant to each foe in the 10-ft Cylinder (1s and a 2 fail: 6)", function()
    K.start({ spells = { "conjure_celestial" }, foes = { K.foe("inside", 8, 1, "ogre"), K.foe("outside", 14, 1, "ogre") } })
    H.rig({ { 1, 1, 1, 1, 1, 1 }, { 2 } })
    local ok, events = K.cast("conjure_celestial", { point = { col = 8, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "saving_throw"), 1, "only the foe in the Cylinder is asked")
    t.eq(H.view("inside").health.hp, 68 - 6)
    t.eq(H.view("outside").health.hp, 68, "30 ft from the point: outside the 10-ft radius")
    t.eq(H.view("caster").res.slots[7], 1)
end)

H.test("Conjure Celestial upcast: +1d12 per slot level above 7 (an 8th-level slot: 7d12)", function()
    K.start({ spells = { "conjure_celestial" }, foes = { K.foe("inside", 8, 1, "ogre") } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1 }, { 2 } })
    t.ok(K.cast("conjure_celestial", { point = { col = 8, row = 1 }, level = 8 }))
    t.eq(H.view("inside").health.hp, 68 - 7)
    t.eq(H.view("caster").res.slots[8], 0)
    t.eq(H.view("caster").res.slots[7], 2, "the 7th-level slots are kept")
end)

H.test("Conjure Celestial: range 90 ft; a point 120 ft away is refused", function()
    K.start({ spells = { "conjure_celestial" }, foes = { K.foe("foe", 26, 3, "ogre") } })
    t.eq(select(2, K.cast("conjure_celestial", { point = { col = 25, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.action, 1)
end)

-- PENDING until the core hooks exist (requests-level7.md). The bodies state the SRD numbers the
-- tests will check; they run once K.custom reports the effect code (R3) and the named hook.

H.test("Arcane Sword: the sword hovers on the point and its melee attack hits the foe 5 ft away: 4d12 + 3 Force (43)", function()
    K.start({ spells = { "arcane_sword" }, foes = { K.foe("foe", 2, 1, "ogre") } })
    H.rig({ { 15 }, { 10, 10, 10, 10 } })
    local ok, events = K.cast("arcane_sword", { point = { col = 4, row = 1 }, target = "foe" })
    t.ok(ok, tostring(events))
    t.eq(H.view("foe").health.hp, 68 - 43)
    local made = require("rules.summons").of(H.ctx(), H.view("caster"), "arcane_sword")
    t.eq(#made, 1, "one sword")
    t.eq(made[1].pos, { col = 4, row = 1 }, "it hovers on the point")
    t.eq(H.view("caster").res.slots[7], 1, "a 7th-level slot is spent")
end)

H.test("Arcane Sword: range 90 ft; a sword placed 95 ft away is refused and nothing is spent", function()
    K.start({ spells = { "arcane_sword" }, foes = { K.foe("far", 21, 1, "ogre") } })
    t.eq(select(2, K.cast("arcane_sword", { point = { col = 20, row = 1 }, target = "far" })), "out_of_range")
    t.eq(H.view("caster").res.action, 1)
    t.eq(H.view("caster").res.slots[7], 2)
end)

H.test("Arcane Sword: the foe must be within 5 ft of the sword; 10 ft away is out of reach", function()
    K.start({ spells = { "arcane_sword" }, foes = { K.foe("foe", 6, 1, "ogre") } })
    t.eq(select(2, K.cast("arcane_sword", { point = { col = 4, row = 1 }, target = "foe" })), "out_of_reach")
    t.eq(H.view("caster").res.slots[7], 2, "nothing spent")
end)

H.test("Arcane Sword: the point must be an open square; a creature standing on it refuses the cast", function()
    K.start({ spells = { "arcane_sword" }, foes = { K.foe("on", 4, 1), K.foe("foe", 6, 1, "ogre") } })
    t.eq(select(2, K.cast("arcane_sword", { point = { col = 4, row = 1 }, target = "foe" })), "occupied")
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Arcane Sword: the sword is a token: nobody can target it and it takes no turn", function()
    K.start({ spells = { "arcane_sword" }, foes = { K.foe("foe", 6, 1, "ogre") } })
    H.rig({ { 15 }, { 1, 1, 1, 1 } })
    t.ok(K.cast("arcane_sword", { point = { col = 5, row = 1 }, target = "foe" }))
    local ctx = H.ctx()
    local sword = require("rules.summons").of(ctx, H.view("caster"), "arcane_sword")[1]
    for _, id in ipairs(require("rules.state").turn().order) do t.ok(id ~= sword.id, "no turn of its own") end
    local _, why = require("rules.spells").valid_target(ctx, require("rules.state").get(ctx, "caster"),
        require("data.spells").arcane_sword, require("rules.state").get(ctx, sword.id))
    t.eq(why, "not_targetable")
end)

H.test("Arcane Sword: the sword ends with Concentration", function()
    K.start({ spells = { "arcane_sword" }, foes = { K.foe("foe", 6, 1, "ogre") } })
    H.rig({ { 15 }, { 1, 1, 1, 1 } })
    t.ok(K.cast("arcane_sword", { point = { col = 5, row = 1 }, target = "foe" }))
    t.eq(#require("rules.summons").of(H.ctx(), H.view("caster"), "arcane_sword"), 1)
    require("rules.concentration").stop(H.ctx(), H.view("caster"), "ended")
    require("rules.spells").sweep(H.ctx())
    t.eq(#require("rules.summons").of(H.ctx(), H.view("caster"), "arcane_sword"), 0)
end)

H.test("Arcane Sword: on a later turn a Bonus Action moves it and attacks again (4d12 + 3, 7 with all 1s)", function()
    K.start({ spells = { "arcane_sword" }, foes = { K.foe("foe", 6, 1, "ogre") } })
    H.rig({ { 15 }, { 10, 10, 10, 10 } })
    t.ok(K.cast("arcane_sword", { point = { col = 5, row = 1 }, target = "foe" }))
    K.next_turn()
    H.rig({ { 15 }, { 1, 1, 1, 1 } })
    t.ok(K.cast("arcane_sword", { token_command = true, target = "foe" }))
    t.eq(H.view("foe").health.hp, 68 - 43 - 7)
    t.eq(H.view("caster").res.bonus_action, 0)
    t.eq(select(2, K.cast("arcane_sword", { token_command = true, target = "foe" })), "no_bonus_action")
end)

H.test("Arcane Sword: its Bonus Action move is at most 30 ft; a foe 75 ft from the sword is too far", function()
    K.start({ spells = { "arcane_sword" }, foes = { K.foe("foe", 6, 1, "ogre") } })
    H.rig({ { 15 }, { 1, 1, 1, 1 } })
    t.ok(K.cast("arcane_sword", { point = { col = 5, row = 1 }, target = "foe" }))
    K.next_turn()
    H.place("foe", 20, 1)
    t.eq(select(2, K.cast("arcane_sword", { token_command = true, target = "foe" })), "too_far")
    t.eq(H.view("caster").res.bonus_action, 1, "nothing spent")
end)

-- The 2024 "later turns" rule: a sword made this turn cannot be commanded until the caster's next turn.
H.test("Arcane Sword: no Bonus Action command on the turn the sword was made", function()
    K.start({ spells = { "arcane_sword" }, foes = { K.foe("foe", 6, 1, "ogre") } })
    H.rig({ { 15 }, { 1, 1, 1, 1 } })
    t.ok(K.cast("arcane_sword", { point = { col = 5, row = 1 }, target = "foe" }))
    t.eq(select(2, K.cast("arcane_sword", { token_command = true, target = "foe" })), "token_made_this_turn")
end)

-- The bead's burst comes when Concentration ends: the caster stops it, then the spells sweep runs.
local function end_bead()
    require("rules.concentration").stop(H.ctx(), H.view("caster"), "ended")
    require("rules.spells").sweep(H.ctx())
end

H.test("Delayed Blast Fireball: nothing until the spell ends, then 12d6 Fire in a 20-ft Sphere", function()
    K.start({ spells = { "delayed_blast_fireball" }, foes = { K.foe("foe", 8, 1, "ogre") } })
    t.ok(K.cast("delayed_blast_fireball", { point = { col = 8, row = 1 } }))
    t.eq(H.view("foe").health.hp, 68, "nothing until the spell ends")
    H.rig({ { 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3 }, { 20 } })
    end_bead()
    t.eq(H.view("foe").health.hp, 68 - 18, "36 halved on a successful save")
end)

H.test("Delayed Blast Fireball: a failed save takes the whole burst", function()
    K.start({ spells = { "delayed_blast_fireball" }, foes = { K.foe("foe", 8, 1, "ogre") } })
    t.ok(K.cast("delayed_blast_fireball", { point = { col = 8, row = 1 } }))
    H.rig({ { 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3 }, { 2 } })
    end_bead()
    t.eq(H.view("foe").health.hp, 68 - 36)
end)

H.test("Delayed Blast Fireball: each caster turn adds 1d6 to the burst (13d6 after one turn)", function()
    K.start({ spells = { "delayed_blast_fireball" }, foes = { K.foe("foe", 8, 1, "ogre") } })
    t.ok(K.cast("delayed_blast_fireball", { point = { col = 8, row = 1 } }))
    require("rules").end_turn("caster")
    t.eq(H.view("caster").res.on_end.delayed_blast_fireball.record.dice, 13)
    H.rig({ { 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3 }, { 20 } })
    end_bead()
    t.eq(H.view("foe").health.hp, 68 - 19, "39 halved on a successful save")
end)

H.test("Delayed Blast Fireball: range 150 ft; a point 160 ft away is refused and nothing is spent", function()
    K.start({ spells = { "delayed_blast_fireball" } })
    t.eq(select(2, K.cast("delayed_blast_fireball", { point = { col = 33, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Divine Word: a failed Charisma save at 21-30 HP: Blinded, Deafened and Stunned for 1 hour", function()
    K.start({ spells = { "divine_word" }, foes = { K.foe("foe", 3, 1, "ogre") } })
    H.patch("foe", "health", { hp = 25 })
    H.rig({ { 2 } })
    t.ok(K.cast("divine_word", { target = "foe" }))
    t.ok(H.view("foe").conditions.blinded)
    t.ok(H.view("foe").conditions.deafened)
    t.ok(H.view("foe").conditions.stunned)
    t.eq(H.view("foe").conditions.stunned.instances[1].ends.turn, (H.view("caster").res.turn_count or 0) + 600)
end)

H.test("Divine Word: at 31-40 HP the failed save leaves Blinded and Deafened for 10 minutes, not Stunned", function()
    K.start({ spells = { "divine_word" }, foes = { K.foe("foe", 3, 1, "ogre") } })
    H.patch("foe", "health", { hp = 35 })
    H.rig({ { 2 } })
    t.ok(K.cast("divine_word", { target = "foe" }))
    t.ok(H.view("foe").conditions.blinded)
    t.ok(not H.view("foe").conditions.stunned)
end)

H.test("Divine Word: a failed save sends a fiend back to its plane for 24 hours", function()
    K.start({ spells = { "divine_word" }, foes = { K.foe("fiend", 3, 1, "imp") } })
    H.patch("fiend", "health", { hp = 25, max = 30 })
    H.rig({ { 2, 2 } }) -- an imp saves with Advantage: both dice fail
    t.ok(K.cast("divine_word", { target = "fiend" }))
    t.ok(require("rules.banish").away(H.view("fiend")), "off the battlefield")
    t.eq(H.view("fiend").conditions.banished.instances[1].ends.turn, (H.view("caster").res.turn_count or 0) + 14400)
end)

H.test("Divine Word: a failed save does not send a Humanoid anywhere; above 50 HP no HP effect", function()
    K.start({ spells = { "divine_word" }, foes = { K.foe("foe", 3, 1, "ogre") } })
    H.rig({ { 2 } })
    t.ok(K.cast("divine_word", { target = "foe" }))
    t.ok(not require("rules.banish").away(H.view("foe")))
    t.ok(not H.view("foe").conditions.stunned, "68 HP: no HP effect")
end)

H.test("Divine Word: a successful Charisma save at 25 HP leaves the creature unaffected", function()
    K.start({ spells = { "divine_word" }, foes = { K.foe("foe", 3, 1, "ogre") } })
    H.patch("foe", "health", { hp = 25 })
    H.rig({ { 20 } })
    t.ok(K.cast("divine_word", { target = "foe" }))
    t.ok(not H.view("foe").conditions.stunned)
end)

H.test("Divine Word: a creature with more than 50 HP is unaffected", function()
    K.start({ spells = { "divine_word" }, foes = { K.foe("foe", 3, 1, "ogre") } })
    H.patch("foe", "health", { hp = 60 })
    H.rig({ { 2 } })
    t.ok(K.cast("divine_word", { target = "foe" }))
    t.ok(not H.view("foe").conditions.stunned)
end)

H.test("Divine Word: range 30 ft; a foe 35 ft away is refused and nothing is spent", function()
    K.start({ spells = { "divine_word" }, foes = { K.foe("far", 8, 1, "ogre") } })
    t.eq(select(2, K.cast("divine_word", { target = "far" })), "out_of_range")
    t.eq(H.view("caster").res.bonus_action, 1)
    t.eq(H.view("caster").res.slots[7], 2)
end)

H.test("Etherealness: you enter the Border Ethereal for up to 8 hours", function()
    if K.pending(K.custom("etherealness"), "Etherealness: Ethereal Plane state (L7-5)") then return end
    K.start({ spells = { "etherealness" } })
    t.ok(K.cast("etherealness", {}))
    t.ok(H.view("caster").conditions.etherealness)
end)

H.test("Etherealness: no Concentration; it lasts 4800 rounds", function()
    if K.pending(K.custom("etherealness"), "Etherealness: duration (L7-5)") then return end
    K.start({ spells = { "etherealness" } })
    t.ok(K.cast("etherealness", {}))
    t.eq(H.view("caster").conditions.etherealness.instances[1].ends.turn, 4800 + (H.view("caster").res.turn_count or 0))
end)

H.test("Fire Storm: 7d10 Fire to each creature in the storm, DEX save half (7 with all 1s)", function()
    K.start({ spells = { "fire_storm" }, foes = { K.foe("foe", 8, 1, "ogre") } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1 }, { 2 } })
    t.ok(K.cast("fire_storm", { points = { { col = 8, row = 1 }, { col = 10, row = 1 } } }))
    t.eq(H.view("foe").health.hp, 68 - 7)
end)

H.test("Fire Storm: a creature outside every Cube takes nothing; a save halves the damage (14 to 7)", function()
    K.start({ spells = { "fire_storm" }, foes = { K.foe("inside", 8, 1, "ogre"), K.foe("outside", 16, 5, "ogre") } })
    H.rig({ { 2, 2, 2, 2, 2, 2, 2 }, { 20 } })
    t.ok(K.cast("fire_storm", { points = { { col = 8, row = 1 }, { col = 10, row = 1 } } }))
    t.eq(H.view("inside").health.hp, 68 - 7)
    t.eq(H.view("outside").health.hp, 68)
end)

H.test("Fire Storm: each Cube must touch another; a lone Cube is refused and nothing is spent", function()
    K.start({ spells = { "fire_storm" } })
    t.eq(select(2, K.cast("fire_storm", { points = { { col = 8, row = 1 } } })), "not_contiguous")
    local apart = { { col = 8, row = 1 }, { col = 20, row = 8 } }
    t.eq(select(2, K.cast("fire_storm", { points = apart })), "not_contiguous", "two Cubes that do not touch")
    t.eq(H.view("caster").res.action, 1)
    t.eq(H.view("caster").res.slots[7], 2)
end)

H.test("Fire Storm: a Cube 160 ft away is refused", function()
    K.start({ spells = { "fire_storm" } })
    t.eq(select(2, K.cast("fire_storm", { points = { { col = 8, row = 1 }, { col = 34, row = 1 } } })), "out_of_range")
end)

H.test("Forcecage: a creature inside is trapped and cannot leave by nonmagical means", function()
    if K.pending(K.custom("forcecage"), "Forcecage: the prison (L7-8)") then return end
    K.start({ spells = { "forcecage" }, foes = { K.foe("foe", 8, 1, "ogre") } })
    t.ok(K.cast("forcecage", { point = { col = 8, row = 1 } }))
    t.ok(H.view("foe").conditions.caged)
end)

H.test("Forcecage: range 100 ft; a point 105 ft away is refused", function()
    if K.pending(K.custom("forcecage"), "Forcecage: range (L7-8)") then return end
    K.start({ spells = { "forcecage" } })
    t.eq(select(2, K.cast("forcecage", { point = { col = 22, row = 1 } })), "out_of_range")
end)

H.test("Plane Shift: you and up to eight linked, willing creatures move to another plane", function()
    if K.pending(K.custom("plane_shift"), "Plane Shift: planar travel (L7-9)") then return end
    K.start({ spells = { "plane_shift" }, allies = { { id = "ally", col = 2, row = 1 } } })
    t.ok(K.cast("plane_shift", { targets = { "ally" } }))
    t.ok(H.view("ally").conditions.on_other_plane)
end)

H.test("Plane Shift: touch range; an unwilling creature is not carried", function()
    if K.pending(K.custom("plane_shift"), "Plane Shift: willing and linked creatures (L7-9)") then return end
    K.start({ spells = { "plane_shift" }, foes = { K.foe("foe", 2, 1, "ogre") } })
    t.ok(not K.cast("plane_shift", { targets = { "foe" } }))
end)

H.test("Prismatic Spray: a 1d8 ray of 1 (Red): 12d6 Fire to each creature in the 60-ft Cone, DEX save half", function()
    if K.pending(K.custom("prismatic_spray"), "Prismatic Spray: ray table (L7-10)") then return end
    K.start({ spells = { "prismatic_spray" }, foes = { K.foe("foe", 4, 1, "ogre") } })
    H.rig({ { 1 }, { 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1 }, { 2 } })
    t.ok(K.cast("prismatic_spray", { toward = { col = 8, row = 1 } }))
    t.eq(H.view("foe").health.hp, 68 - 12)
end)

H.test("Prismatic Spray: a creature outside the Cone takes nothing", function()
    if K.pending(K.custom("prismatic_spray"), "Prismatic Spray: the Cone (L7-10)") then return end
    K.start({ spells = { "prismatic_spray" }, foes = { K.foe("foe", 1, 8, "ogre") } })
    t.ok(K.cast("prismatic_spray", { toward = { col = 8, row = 1 } }))
    t.eq(H.view("foe").health.hp, 68)
end)

H.test("Project Image: a copy at a place you have seen, within 500 miles; it vanishes when it takes damage", function()
    if K.pending(K.custom("project_image"), "Project Image: the copy (L7-11)") then return end
    K.start({ spells = { "project_image" } })
    t.ok(K.cast("project_image", { point = { col = 6, row = 1 } }))
    t.ok(H.view("caster").conditions.project_image)
end)

H.test("Project Image: a place you have not seen is refused", function()
    if K.pending(K.custom("project_image"), "Project Image: seen places (L7-11)") then return end
    K.start({ spells = { "project_image" } })
    t.ok(not K.cast("project_image", { point = { col = 20, row = 9 } }))
end)

H.test("Reverse Gravity: a foe in the 50-ft Cylinder falls up and hovers at its top", function()
    if K.pending(K.custom("reverse_gravity"), "Reverse Gravity: upward fall (L7-12)") then return end
    K.start({ spells = { "reverse_gravity" }, foes = { K.foe("foe", 8, 1, "ogre") } })
    H.rig({ { 2 } })
    t.ok(K.cast("reverse_gravity", { point = { col = 8, row = 1 } }))
    t.ok(H.view("foe").conditions.hovering)
end)

H.test("Reverse Gravity: range 100 ft; a point 105 ft away is refused", function()
    if K.pending(K.custom("reverse_gravity"), "Reverse Gravity: range (L7-12)") then return end
    K.start({ spells = { "reverse_gravity" } })
    t.eq(select(2, K.cast("reverse_gravity", { point = { col = 22, row = 1 } })), "out_of_range")
end)

H.test("Symbol (Death): a triggered glyph deals 10d10 Necrotic to each target, Constitution save half", function()
    if K.pending(K.custom("symbol"), "Symbol: triggered glyph (L7-13)") then return end
    K.start({ spells = { "symbol" }, foes = { K.foe("foe", 8, 1, "ogre") } })
    H.rig({ { 5, 5, 5, 5, 5, 5, 5, 5, 5, 5 }, { 2 } })
    t.ok(K.cast("symbol", { point = { col = 8, row = 1 }, option = "death" }))
    t.eq(H.view("foe").health.hp, 68 - 50)
end)

H.test("Symbol: a glyph must be inscribed within reach (touch); a foe 5 ft away is refused", function()
    if K.pending(K.custom("symbol"), "Symbol: touch range (L7-13)") then return end
    K.start({ spells = { "symbol" }, foes = { K.foe("foe", 2, 1, "ogre") } })
    t.ok(not K.cast("symbol", { point = { col = 2, row = 1 }, option = "death" }))
end)

H.test("Teleport: you arrive at a destination you know, On Target when very familiar", function()
    if K.pending(K.custom("teleport"), "Teleport: familiarity table (L7-14)") then return end
    K.start({ spells = { "teleport" } })
    t.ok(K.cast("teleport", { point = { col = 20, row = 1 }, familiarity = "very_familiar" }))
    t.eq(H.view("caster").pos.col, 20)
end)

H.test("Teleport: the group must be within 10 ft; an ally 15 ft away is not carried", function()
    if K.pending(K.custom("teleport"), "Teleport: group range (L7-14)") then return end
    K.start({ spells = { "teleport" }, allies = { { id = "ally", col = 5, row = 1 } } })
    t.ok(K.cast("teleport", { point = { col = 20, row = 1 }, targets = { "ally" } }))
    t.eq(H.view("ally").pos.col, 5)
end)

return {}
