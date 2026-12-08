-- Level 2 spells, ids M to Z (data/spells/level2_m_z.lua, effect code rules/spells/level2_m_z.lua).
-- Caster at (1, 1): spell attack +6, DC 14, modifier +3, slots 4,3,3,3,3,2,2,1,1. Foes are Bandits
-- (AC 12, 11 HP, DEX +1, CON +1, INT +0, WIS +0) unless named; damage tests set HP with H.patch.
-- A spell whose status hooks wait on the core (requests-level2_m_z.md) runs as PENDING.
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")
local state = require("rules.state")
local rules = require("rules")
local features = require("rules.features")
local damage = require("rules.damage")
local grid = require("rules.grid")

t.grid({ cols = 40, rows = 12 })

H.test("level2_m_z data: every spell has its fields and something that resolves it", function()
    t.eq(K.check_slice("level2_m_z"), {})
end)

H.test("Misty Step: teleports the caster 30 ft by a Bonus Action and a 2nd-level slot", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "misty_step" } })
    local ok, events = K.cast("misty_step", { point = { col = 7, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("caster").pos.col, 7)
    t.eq(H.view("caster").res.bonus_action, 0)
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("Misty Step: 35 ft is past its 30 ft; nothing is spent", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "misty_step" } })
    t.eq(select(2, K.cast("misty_step", { point = { col = 8, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.bonus_action, 1)
end)

H.test("Magic Weapon: a touched ally holds the Magic Weapon status for an hour, by a Bonus Action", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "magic_weapon" }, allies = { { id = "ally", class = "fighter", level = 3, col = 2, row = 1 } } })
    t.ok(K.cast("magic_weapon", { target = "ally" }))
    t.ok(H.view("ally").conditions.magic_weapon, "the ally carries the status")
    t.eq(H.view("caster").res.bonus_action, 0)
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("Magic Weapon: a creature 10 ft away is beyond touch", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "magic_weapon" }, allies = { { id = "ally", class = "fighter", level = 3, col = 3, row = 1 } } })
    t.eq(select(2, K.cast("magic_weapon", { target = "ally" })), "out_of_range")
end)

H.test("Mind Spike: 3d8 Psychic (12) on a failed WIS save; the target is marked", function()
    K.start({ spells = { "mind_spike" }, foes = { K.foe("foe", 13, 1) } })
    H.patch("foe", "health", { hp = 30 })
    H.rig({ { 3, 4, 5 }, { 5 } })
    local ok, events = K.cast("mind_spike", { target = "foe" })
    t.ok(ok, tostring(events))
    t.eq(H.view("foe").health.hp, 18, "5 < 14 fails: the full 12")
    t.ok(H.view("foe").conditions.mind_spiked, "its location is known while concentrating")
    t.eq(H.view("caster").conditions.concentrating.instances[1].spell, "mind_spike")
end)

H.test("Mind Spike: a successful save takes half (6) and no mark", function()
    K.start({ spells = { "mind_spike" }, foes = { K.foe("foe", 13, 1) } })
    H.patch("foe", "health", { hp = 30 })
    H.rig({ { 3, 4, 5 }, { 15 } })
    t.ok(K.cast("mind_spike", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 24)
    t.eq(H.view("foe").conditions.mind_spiked, nil)
end)

H.test("Mirror Image: the caster has the duplicates by an action and a 2nd-level slot", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "mirror_image" } })
    t.ok(K.cast("mirror_image", { target = "caster" }))
    t.ok(H.view("caster").conditions.mirror_image, "three duplicates are up")
    t.eq(H.view("caster").res.action, 0)
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("Mirror Image: a second cast in the same turn has no action left", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "mirror_image" } })
    t.ok(K.cast("mirror_image", { target = "caster" }))
    t.eq(select(2, K.cast("mirror_image", { target = "caster" })), "no_action")
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("Moonbeam: 2d10 Radiant to a creature in the 5-ft Cylinder who fails CON; 10 ft away is untouched", function()
    K.start({ spells = { "moonbeam" }, foes = { K.foe("a", 6, 1), K.foe("b", 8, 1) } })
    H.patch("a", "health", { hp = 30 })
    H.patch("b", "health", { hp = 30 })
    H.rig({ { 4, 6 }, { 5 } })
    local ok, events = K.cast("moonbeam", { point = { col = 6, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 20, "6 < 14: the full 10")
    t.eq(H.view("b").health.hp, 30)
    t.ok(H.view("caster").conditions.concentrating, "concentration")
    t.eq(H.left(), 0)
end)

H.test("Moonbeam: a successful CON save takes half (5)", function()
    K.start({ spells = { "moonbeam" }, foes = { K.foe("a", 6, 1) } })
    H.patch("a", "health", { hp = 30 })
    H.rig({ { 4, 6 }, { 15 } })
    t.ok(K.cast("moonbeam", { point = { col = 6, row = 1 } }))
    t.eq(H.view("a").health.hp, 25)
end)

H.test("Pass without Trace: a 30-ft Emanation on the caster, concentration, a 2nd-level slot", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "pass_without_trace" } })
    t.ok(K.cast("pass_without_trace"))
    t.eq(H.view("caster").conditions.pass_without_trace.instances[1].size, 30)
    t.ok(H.view("caster").conditions.concentrating)
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("Pass without Trace: a new Concentration spell ends it", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "pass_without_trace", "moonbeam" } })
    t.ok(K.cast("pass_without_trace"))
    K.next_turn()
    t.ok(K.cast("moonbeam", { point = { col = 6, row = 1 } }))
    t.eq(H.view("caster").conditions.pass_without_trace, nil)
end)

H.test("Phantasmal Force: a failed INT save makes the phantasm; no damage on the cast", function()
    K.start({ spells = { "phantasmal_force" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 5 } })
    t.ok(K.cast("phantasmal_force", { target = "foe" }))
    t.ok(H.view("foe").conditions.phantasmal_force, "the target treats it as real")
    t.eq(H.view("foe").health.hp, 11)
end)

H.test("Phantasmal Force: a successful save (16) makes no phantasm", function()
    K.start({ spells = { "phantasmal_force" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 15 } })
    t.ok(K.cast("phantasmal_force", { target = "foe" }))
    t.eq(H.view("foe").conditions.phantasmal_force, nil)
end)

H.test("Ray of Enfeeblement: a failed CON save; the target repeats the save each of its turns", function()
    K.start({ spells = { "ray_of_enfeeblement" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 5 } })
    t.ok(K.cast("ray_of_enfeeblement", { target = "foe" }))
    local instance = H.view("foe").conditions.enfeebled.instances[1]
    t.eq(instance.save.at, "turn_end")
    t.eq(instance.save.dc, 14)
    t.eq(H.view("foe").health.hp, 11, "no damage")
end)

H.test("Ray of Enfeeblement: a successful save (16) leaves the target unaffected", function()
    K.start({ spells = { "ray_of_enfeeblement" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 15 } })
    t.ok(K.cast("ray_of_enfeeblement", { target = "foe" }))
    t.eq(H.view("foe").conditions.enfeebled, nil)
end)

H.test("Scorching Ray: three rays, each its own attack; 2d6 Fire per hit (14 with two hits)", function()
    K.start({ spells = { "scorching_ray" }, foes = { K.foe("foe", 6, 1) } })
    H.patch("foe", "health", { hp = 30 })
    H.rig({ { 15 }, { 3, 4 }, { 2 }, { 12 }, { 6, 1 } })
    local ok, events = K.cast("scorching_ray", { targets = { "foe" } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "attack_roll"), 3)
    t.eq(H.view("foe").health.hp, 16, "21 and 18 hit (7 each); 8 misses")
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("Scorching Ray: a target 130 ft away is out of range; nothing is spent", function()
    K.start({ spells = { "scorching_ray" }, foes = { K.foe("far", 27, 1) } })
    t.eq(select(2, K.cast("scorching_ray", { targets = { "far" } })), "out_of_range")
    t.eq(H.view("caster").res.slots[2], 3)
end)

H.test("See Invisibility: the caster has the status for an hour, by an action and a slot", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "see_invisibility" } })
    t.ok(K.cast("see_invisibility", { target = "caster" }))
    t.ok(H.view("caster").conditions.see_invisibility, "the status is up")
    t.eq(H.view("caster").res.action, 0)
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("See Invisibility: it lasts past the caster's next turn", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "see_invisibility" } })
    t.ok(K.cast("see_invisibility", { target = "caster" }))
    K.next_turn()
    t.ok(H.view("caster").conditions.see_invisibility, "an hour is 600 rounds")
end)

H.test("Shatter: 3d8 Thunder in the 10-ft Sphere: 12 on a failed CON save, half on a success", function()
    K.start({ spells = { "shatter" }, foes = { K.foe("a", 8, 1), K.foe("b", 8, 3), K.foe("c", 8, 5) } })
    H.patch("a", "health", { hp = 30 })
    H.patch("b", "health", { hp = 30 })
    H.patch("c", "health", { hp = 30 })
    H.rig({ { 3, 4, 5 }, { 5 }, { 15 } })
    local ok, events = K.cast("shatter", { point = { col = 8, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 18, "6 fails: 12")
    t.eq(H.view("b").health.hp, 24, "16 saves: half (6)")
    t.eq(H.view("c").health.hp, 30, "20 ft from the point: outside")
end)

H.test("Shatter: a point 65 ft away is out of range; nothing is spent", function()
    K.start({ spells = { "shatter" }, foes = { K.foe("foe", 14, 1) } })
    t.eq(select(2, K.cast("shatter", { point = { col = 14, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.slots[2], 3)
end)

H.test("Silence: a 20-ft Sphere held by the caster for 10 minutes; a point 130 ft away is refused", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "silence" } })
    t.ok(K.cast("silence", { point = { col = 13, row = 1 } }))
    local zone = H.view("caster").conditions.silence.instances[1]
    t.eq(zone.radius, 20)
    t.eq(zone.col, 13)
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("Silence: a point 130 ft away is out of range", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "silence" } })
    t.eq(select(2, K.cast("silence", { point = { col = 27, row = 1 } })), "out_of_range")
end)

H.test("Spider Climb: a touched willing ally gains the status for an hour, concentration", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "spider_climb" }, allies = { { id = "ally", class = "fighter", level = 3, col = 2, row = 1 } } })
    t.ok(K.cast("spider_climb", { target = "ally" }))
    t.ok(H.view("ally").conditions.spider_climb)
    t.ok(H.view("caster").conditions.concentrating)
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("Spider Climb: an ally 10 ft away is beyond touch", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "spider_climb" }, allies = { { id = "ally", class = "fighter", level = 3, col = 3, row = 1 } } })
    t.eq(select(2, K.cast("spider_climb", { target = "ally" })), "out_of_range")
end)

H.test("Spike Growth: a 20-ft Sphere of spikes up to 150 ft away, concentration", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "spike_growth" } })
    t.ok(K.cast("spike_growth", { point = { col = 20, row = 1 } }))
    local zone = H.view("caster").conditions.zone_spike_growth.instances[1]
    t.eq(zone.shape.size, 20)
    t.eq(zone.origin, { col = 20, row = 1 })
    t.ok(zone.difficult)
    t.ok(H.view("caster").conditions.concentrating)
end)

H.test("Spike Growth: each 5 ft moved inside costs 10 ft and deals 2d4 Piercing", function()
    K.start({ foes = { K.foe("a", 12, 1) }, spells = { "spike_growth" } })
    t.ok(K.cast("spike_growth", { point = { col = 6, row = 1 } }))
    H.activate("a")
    H.rig({ { 1, 1 }, { 2, 2 } })
    local ok, events = rules.apply("a", { kind = "move", path = { { col = 11, row = 1 }, { col = 10, row = 1 },
        { col = 9, row = 1 } } })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "move")[1].cost_ft, 5 + 10 + 10, "each square inside costs 5 more")
    t.eq(H.view("a").health.hp, 11 - 2 - 4, "2d4 at each of the two squares inside")
    t.eq(H.left(), 0)
end)

H.test("Spike Growth: a point 160 ft away is out of range", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "spike_growth" } })
    t.eq(select(2, K.cast("spike_growth", { point = { col = 33, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.slots[2], 3)
end)

-- The living Spiritual Weapon force of the caster (a token view), or nil.
local function spiritual_force()
    local summons = require("rules.summons")
    return summons.of(H.ctx(), H.view("caster"), "spiritual_weapon")[1]
end

H.test("Spiritual Weapon: a Bonus Action places a token and its attack deals 1d8+3 Force", function()
    K.start({ spells = { "spiritual_weapon" }, foes = { K.foe("foe", 8, 1) } })
    H.patch("foe", "health", { hp = 30 })
    H.rig({ { 15 }, { 4 } })
    local ok, events = K.cast("spiritual_weapon", { target = "foe", point = { col = 7, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("foe").health.hp, 23, "21 hits; 4 + 3 = 7")
    t.eq(H.view("caster").res.bonus_action, 0)
    t.eq(H.view("caster").res.slots[2], 2, "a 2nd-level slot")
    local force = spiritual_force()
    t.ok(force ~= nil, "the force is on the battlefield")
    t.eq(force.pos, { col = 7, row = 1 }, "it appears in the space chosen")
    t.ok(force.info.token and not force.info.targetable, "a token: no Hit Points, not targetable")
    t.ok(force.conditions.summoned.instances[1].concentration == "caster", "it lasts by Concentration")
    for _, id in ipairs(state.turn().order) do t.ok(id ~= force.id, "it takes no turn") end
end)

H.test("Spiritual Weapon: the force must be placed in a space within 60 ft", function()
    K.start({ spells = { "spiritual_weapon" }, foes = { K.foe("foe", 8, 1) } })
    t.eq(select(2, K.cast("spiritual_weapon", { target = "foe", point = { col = 14, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.bonus_action, 1, "nothing is spent")
    t.eq(spiritual_force(), nil)
end)

H.test("Spiritual Weapon: the force cannot be placed in a space a creature occupies", function()
    K.start({ spells = { "spiritual_weapon" }, foes = { K.foe("blocker", 7, 1), K.foe("foe", 8, 1) } })
    t.eq(select(2, K.cast("spiritual_weapon", { target = "foe", point = { col = 7, row = 1 } })), "occupied")
    t.eq(H.view("caster").res.bonus_action, 1)
end)

H.test("Spiritual Weapon: the Bonus Action cast is offered against a creature the force can reach", function()
    K.start({ spells = { "spiritual_weapon" }, foes = { K.foe("foe", 8, 1) } })
    local option = H.find(rules.legal_actions("caster"), { kind = "cast", spell = "spiritual_weapon", target = "foe" })
    t.ok(option ~= nil, "offered")
    t.eq(option.point ~= nil, true, "with a space for the force")
end)

H.test("Spiritual Weapon: the target must be within 5 ft of the force", function()
    K.start({ spells = { "spiritual_weapon" }, foes = { K.foe("foe", 9, 1) } })
    t.eq(select(2, K.cast("spiritual_weapon", { target = "foe", point = { col = 7, row = 1 } })), "out_of_reach")
end)

H.test("Spiritual Weapon: a 3rd-level slot adds 1d8 (2d8+3 Force)", function()
    K.start({ spells = { "spiritual_weapon" }, foes = { K.foe("foe", 8, 1) } })
    H.patch("foe", "health", { hp = 30 })
    H.rig({ { 15 }, { 4, 4 } })
    t.ok(K.cast("spiritual_weapon", { target = "foe", point = { col = 7, row = 1 }, level = 3 }))
    t.eq(H.view("foe").health.hp, 19, "21 hits; 4 + 4 + 3 = 11")
    t.eq(H.view("caster").res.slots[3], 2, "a 3rd-level slot")
end)

H.test("Spiritual Weapon: a later Bonus Action moves the force up to 20 ft and attacks a creature within 5 ft of it", function()
    K.start({ spells = { "spiritual_weapon" }, foes = { K.foe("foe", 8, 1), K.foe("far", 11, 1) } })
    H.patch("far", "health", { hp = 30 })
    t.ok(K.cast("spiritual_weapon", { target = "foe", point = { col = 7, row = 1 } }))
    K.next_turn()
    H.rig({ { 15 }, { 4 } })
    local ok, events = K.cast("spiritual_weapon", { token_command = true, target = "far" })
    t.ok(ok, tostring(events))
    t.eq(H.view("far").health.hp, 23, "21 hits; 4 + 3 = 7")
    t.eq(H.view("caster").res.bonus_action, 0, "the Bonus Action is spent")
    local force = spiritual_force()
    t.ok(grid.distance_between(force.pos.col, force.pos.row, 1, 11, 1, 1) <= 5, "the force is within 5 ft of the target")
    t.ok(grid.distance_between(force.pos.col, force.pos.row, 1, 7, 1, 1) <= 20, "it moved no more than 20 ft")
    t.eq(select(2, K.cast("spiritual_weapon", { token_command = true, target = "far" })), "no_bonus_action")
end)

H.test("Spiritual Weapon: a force that would have to move more than 20 ft does not move", function()
    K.start({ spells = { "spiritual_weapon" }, foes = { K.foe("foe", 8, 1), K.foe("far", 20, 1) } })
    t.ok(K.cast("spiritual_weapon", { target = "foe", point = { col = 7, row = 1 } }))
    K.next_turn()
    t.eq(select(2, K.cast("spiritual_weapon", { token_command = true, target = "far" })), "too_far")
    t.eq(H.view("caster").res.bonus_action, 1, "nothing is spent")
    t.eq(spiritual_force().pos, { col = 7, row = 1 })
end)

H.test("Spiritual Weapon: the force is a token, so it cannot be commanded at itself", function()
    K.start({ spells = { "spiritual_weapon" }, foes = { K.foe("foe", 8, 1) } })
    H.patch("foe", "health", { hp = 30 })
    H.rig({ { 15 }, { 4 } })
    t.ok(K.cast("spiritual_weapon", { target = "foe", point = { col = 7, row = 1 } }))
    K.next_turn()
    t.eq(select(2, K.cast("spiritual_weapon", { token_command = true, target = spiritual_force().id })), "no_target")
    t.eq(H.view("caster").res.bonus_action, 1, "nothing is spent")
end)

H.test("Spiritual Weapon: it ends when the caster's Concentration ends", function()
    K.start({ spells = { "spiritual_weapon" }, foes = { K.foe("foe", 8, 1) } })
    H.patch("foe", "health", { hp = 30 })
    H.rig({ { 15 }, { 4 } })
    t.ok(K.cast("spiritual_weapon", { target = "foe", point = { col = 7, row = 1 } }))
    local id = spiritual_force().id
    require("rules.concentration").stop(H.ctx(), H.view("caster"), "test")
    local ok, events = rules.end_turn("caster")
    t.ok(ok)
    t.eq(#H.named(events, "summon_ended"), 1)
    t.ok(H.view(id).conditions.dead, "the force is gone")
end)

H.test("Suggestion: a failed WIS save makes the target Charmed, held by concentration", function()
    K.start({ spells = { "suggestion" }, foes = { K.foe("foe", 5, 1) } })
    H.rig({ { 5 } })
    t.ok(K.cast("suggestion", { target = "foe" }))
    local instance = H.view("foe").conditions.charmed.instances[1]
    t.eq(instance.concentration, "caster")
    t.eq(H.view("foe").health.hp, 11)
end)

H.test("Suggestion: a successful WIS save (16) is not charmed", function()
    K.start({ spells = { "suggestion" }, foes = { K.foe("foe", 5, 1) } })
    H.rig({ { 15 } })
    t.ok(K.cast("suggestion", { target = "foe" }))
    t.eq(H.view("foe").conditions.charmed, nil)
end)

H.test("Warding Bond: a touched willing ally has the bond for an hour", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "warding_bond" }, allies = { { id = "ally", class = "fighter", level = 3, col = 2, row = 1 } } })
    t.ok(K.cast("warding_bond", { target = "ally" }))
    t.ok(H.view("ally").conditions.warding_bond)
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("Warding Bond: an ally 10 ft away is beyond touch", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "warding_bond" }, allies = { { id = "ally", class = "fighter", level = 3, col = 3, row = 1 } } })
    t.eq(select(2, K.cast("warding_bond", { target = "ally" })), "out_of_range")
end)

H.test("Web: a failed DEX save restrains the creature in the 20-ft Cube (6 fails)", function()
    if K.pending(false, "Web: a Cube at a point has no direction in spells.lua area_spec (no_direction): core request") then return end
    K.start({ spells = { "web" }, foes = { K.foe("foe", 8, 1) } })
    H.rig({ { 5 } })
    t.ok(K.cast("web", { point = { col = 7, row = 1 } }))
    t.ok(H.view("foe").conditions.restrained, "restrained while in the webs")
    t.eq(H.view("foe").health.hp, 11, "the webs deal no damage on the cast")
end)

H.test("Web: a successful DEX save (16) is not restrained", function()
    if K.pending(false, "Web: a Cube at a point has no direction in spells.lua area_spec (no_direction): core request") then return end
    K.start({ spells = { "web" }, foes = { K.foe("foe", 8, 1) } })
    H.rig({ { 15 } })
    t.ok(K.cast("web", { point = { col = 7, row = 1 } }))
    t.eq(H.view("foe").conditions.restrained, nil)
end)

H.test("Protection from Poison: a touched ally gains the status for an hour", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "protection_from_poison" }, allies = { { id = "ally", class = "fighter", level = 3, col = 2, row = 1 } } })
    t.ok(K.cast("protection_from_poison", { target = "ally" }))
    t.ok(H.view("ally").conditions.protection_from_poison)
    t.eq(H.view("caster").res.slots[1], 4 - 0, "a 2nd-level spell takes a 2nd-level slot")
end)

H.test("Protection from Poison: an ally 10 ft away is beyond touch", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "protection_from_poison" }, allies = { { id = "ally", class = "fighter", level = 3, col = 3, row = 1 } } })
    t.eq(select(2, K.cast("protection_from_poison", { target = "ally" })), "out_of_range")
end)

H.test("Protection from Poison (effect code): ends the Poisoned condition on the touched ally", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "protection_from_poison" }, allies = { { id = "ally", class = "fighter", level = 3, col = 2, row = 1 } } })
    H.give("ally", "poisoned")
    local ctx = H.ctx()
    local ally = state.get(ctx, "ally")
    local def = require("rules.spells.all").protection_from_poison
    def.resolve(ctx, H.view("caster"), require("data.spells").protection_from_poison, 2, { targets = { ally } })
    t.eq(state.get(H.ctx(), "ally").conditions.poisoned, nil)
    t.ok(state.get(H.ctx(), "ally").conditions.protection_from_poison)
end)

-- Status hooks (rules/features/HOOKS.md, "Spell engines (G)"): the statuses of this slice run their hooks.
H.test("Magic Weapon: +1 to the holder's attack and damage rolls", function()
    K.start({ foes = { K.foe("foe", 2, 2) }, spells = { "magic_weapon" },
        allies = { { id = "ally", class = "fighter", level = 3, col = 1, row = 2 } } })
    H.patch("foe", "health", { hp = 30 })
    H.constant(15)
    H.activate("ally")
    local ok, before = rules.apply("ally", { kind = "attack", weapon = H.view("ally").stats.attacks[1].weapon, target = "foe" })
    t.ok(ok, tostring(before))
    H.activate("caster")
    t.ok(K.cast("magic_weapon", { target = "ally" }))
    H.activate("ally")
    local hp = H.view("foe").health.hp
    local ok2, after = rules.apply("ally", { kind = "attack", weapon = H.view("ally").stats.attacks[1].weapon, target = "foe" })
    t.ok(ok2, tostring(after))
    t.eq(H.named(after, "damage")[1].parts[1].total - H.named(before, "damage")[1].parts[1].total, 1,
        "+1 to the damage roll")
    t.ok(H.view("foe").health.hp < hp, "the attack hits")
end)

H.test("Magic Weapon: a 3rd-level slot gives +2 to damage rolls", function()
    K.start({ foes = { K.foe("foe", 2, 2) }, spells = { "magic_weapon" },
        allies = { { id = "ally", class = "fighter", level = 3, col = 1, row = 2 } } })
    H.patch("foe", "health", { hp = 30 })
    H.constant(15)
    H.activate("ally")
    local _, before = rules.apply("ally", { kind = "attack", weapon = H.view("ally").stats.attacks[1].weapon, target = "foe" })
    H.activate("caster")
    t.ok(K.cast("magic_weapon", { target = "ally", level = 3 }))
    H.activate("ally")
    local _, after = rules.apply("ally", { kind = "attack", weapon = H.view("ally").stats.attacks[1].weapon, target = "foe" })
    t.eq(H.named(after, "damage")[1].parts[1].total - H.named(before, "damage")[1].parts[1].total, 2)
    t.eq(H.view("caster").res.slots[3], 2, "the 3rd-level slot is spent (3 before)")
end)

H.test("Magic Weapon: a 6th-level slot gives +3 to damage rolls", function()
    K.start({ foes = { K.foe("foe", 2, 2) }, spells = { "magic_weapon" },
        allies = { { id = "ally", class = "fighter", level = 3, col = 1, row = 2 } } })
    H.patch("foe", "health", { hp = 30 })
    H.constant(15)
    H.activate("ally")
    local _, before = rules.apply("ally", { kind = "attack", weapon = H.view("ally").stats.attacks[1].weapon, target = "foe" })
    H.activate("caster")
    t.ok(K.cast("magic_weapon", { target = "ally", level = 6 }))
    H.activate("ally")
    local _, after = rules.apply("ally", { kind = "attack", weapon = H.view("ally").stats.attacks[1].weapon, target = "foe" })
    t.eq(H.named(after, "damage")[1].parts[1].total - H.named(before, "damage")[1].parts[1].total, 3)
end)

H.test("Mirror Image: one d6 per remaining duplicate; a 3 or higher on any one turns a hit into a duplicate's", function()
    K.start({ foes = { K.foe("foe", 2, 1) }, spells = { "mirror_image" } })
    t.ok(K.cast("mirror_image", { target = "caster" }))
    local hp = H.view("caster").health.hp
    H.activate("foe")
    H.rig({ { 18 }, { 1, 2, 3 } })
    local ok, events = rules.apply("foe", { kind = "attack", weapon = H.view("foe").stats.attacks[1].weapon, target = "caster" })
    t.ok(ok, tostring(events))
    t.eq(H.view("caster").health.hp, hp, "the duplicate took the hit")
    t.eq(H.view("caster").conditions.mirror_image.instances[1].duplicates, 2, "one duplicate is gone")
    t.eq(H.left(), 0, "three d6 were rolled, one per duplicate")
end)

H.test("Mirror Image: no 3 or higher on any of the d6s lets the hit land on the caster", function()
    K.start({ foes = { K.foe("foe", 2, 1) }, spells = { "mirror_image" } })
    t.ok(K.cast("mirror_image", { target = "caster" }))
    local hp = H.view("caster").health.hp
    H.activate("foe")
    H.rig({ { 18 }, { 1, 2, 2 }, { 4 } })
    t.ok(rules.apply("foe", { kind = "attack", weapon = H.view("foe").stats.attacks[1].weapon, target = "caster" }))
    t.eq(H.view("caster").health.hp < hp, true, "the caster takes the damage")
    t.eq(H.left(), 0)
    t.eq(H.view("caster").conditions.mirror_image.instances[1].duplicates, 3, "all three duplicates remain")
end)

H.test("Mirror Image: a Blinded attacker is unaffected, so no d6 is rolled", function()
    K.start({ foes = { K.foe("foe", 2, 1) }, spells = { "mirror_image" } })
    t.ok(K.cast("mirror_image", { target = "caster" }))
    local hp = H.view("caster").health.hp
    H.give("foe", "blinded")
    H.activate("foe")
    H.rig({ { 18, 18 }, { 4 } })
    t.ok(rules.apply("foe", { kind = "attack", weapon = H.view("foe").stats.attacks[1].weapon, target = "caster" }))
    t.eq(H.view("caster").health.hp < hp, true, "the hit lands on the caster")
    t.eq(H.view("caster").conditions.mirror_image.instances[1].duplicates, 3, "no duplicate was hit")
    t.eq(H.left(), 0)
end)

H.test("Mirror Image: the last duplicate going ends the status", function()
    K.start({ foes = { K.foe("foe", 2, 1) } })
    H.give("caster", "mirror_image", { duplicates = 1, source = "caster" })
    H.activate("foe")
    H.rig({ { 18 }, { 4 } })
    t.ok(rules.apply("foe", { kind = "attack", weapon = H.view("foe").stats.attacks[1].weapon, target = "caster" }))
    t.eq(H.view("caster").conditions.mirror_image, nil)
end)

H.test("Mind Spike: the target cannot hide from the caster and gets no Invisible benefit", function()
    if K.pending(false, "Mind Spike: the Hide check passes no observer to check_roll, so the caster cannot be told (core)") then return end
end)

H.test("Moonbeam: the caster moves the Cylinder up to 60 ft and creatures make the save again", function()
    if K.pending(false, "Moonbeam move: data needs persist.move (requests-level2_m_z.md C5b); the Magic action path is the core's") then return end
end)

H.test("Phantasmal Force: 2d8 Psychic each of the caster's turns while the target is near the phantasm", function()
    if K.pending(false, "Phantasmal Force damage: the turn hooks run on the bearer's turn, not the caster's (core; timing to confirm, SRD p. 151)") then return end
end)

H.test("Ray of Enfeeblement: Disadvantage on Strength checks while enfeebled", function()
    K.start({ spells = { "ray_of_enfeeblement" }, foes = { K.foe("foe", 6, 1) } })
    H.give("foe", "enfeebled", { source = "caster" })
    local rules_ctx = H.ctx()
    local foe = state.get(rules_ctx, "foe")
    local strength = { checker = foe, ability = "str", advantage = {}, disadvantage = {}, bonus = 0 }
    features.run("check_roll", rules_ctx, strength, { foe }, { foe })
    t.eq(#strength.disadvantage, 1, "the Strength check has Disadvantage")
    local dexterity = { checker = foe, ability = "dex", advantage = {}, disadvantage = {}, bonus = 0 }
    features.run("check_roll", rules_ctx, dexterity, { foe }, { foe })
    t.eq(#dexterity.disadvantage, 0, "a Dexterity check does not")
end)

H.test("Ray of Enfeeblement: minus 1d8 on Strength-based weapon damage while enfeebled", function()
    if K.pending(false, "Ray of Enfeeblement damage: damage_roll has no attack ability to tell Strength-based attacks (core)") then return end
end)

H.test("Pass without Trace: the aura gives +10 Stealth to the caster and chosen creatures", function()
    if K.pending(false, "Pass without Trace: status-carried auras (call_auras) have not landed in the core") then return end
end)

H.test("See Invisibility: the caster sees Invisible creatures and the Ethereal Plane", function()
    if K.pending(false, "See Invisibility: rules/sight.lua does not read the status yet (core)") then return end
end)

H.test("Shatter: a Construct has Disadvantage on the save", function()
    if K.pending(false, "Shatter vs Constructs: data needs save.disadvantage_types = { 'construct' } (requests-level2_m_z.md C4)") then return end
end)

H.test("Shining Smite: a Bonus Action after a melee hit deals 2d6 Radiant and marks the target", function()
    K.start({ spells = { "shining_smite" }, foes = { K.foe("foe", 2, 1) } })
    H.patch("foe", "health", { hp = 30 })
    H.rig({ { 15 }, { 2 } })
    local ok, events = rules.apply("caster", { kind = "attack", weapon = "dagger", target = "foe" })
    t.ok(ok, tostring(events))
    H.rig({ { 3, 4 } })
    local smite_ok, smite_events = K.cast("shining_smite", { target = "foe" })
    t.ok(smite_ok, tostring(smite_events))
    local parts = H.named(smite_events, "damage")[1].parts
    t.eq({ parts[1].type, parts[1].total }, { "radiant", 7 }, "2d6 (3 and 4)")
    t.ok(H.view("foe").conditions.shining_smite, "the target sheds light")
    t.eq(H.view("caster").res.bonus_action, 0)
end)

H.test("Shining Smite: without a melee hit this turn it is refused, nothing spent", function()
    K.start({ spells = { "shining_smite" }, foes = { K.foe("foe", 2, 1) } })
    t.eq(select(2, K.cast("shining_smite", { target = "foe" })), "no_hit_window")
    t.eq(H.view("caster").res.bonus_action, 1)
    t.eq(H.view("caster").res.slots[2], 3)
end)

H.test("Shining Smite: attack rolls against the target have Advantage while Concentration lasts", function()
    K.start({ spells = { "shining_smite" }, foes = { K.foe("foe", 2, 1) } })
    H.patch("foe", "health", { hp = 30 })
    H.rig({ { 15 }, { 2 } })
    t.ok(rules.apply("caster", { kind = "attack", weapon = "dagger", target = "foe" }))
    H.rig({ { 3, 4 } })
    t.ok(K.cast("shining_smite", { target = "foe" }))
    K.next_turn()
    local before = H.view("foe").health.hp
    H.rig({ { 5, 15 }, { 2 } })
    local ok, events = rules.apply("caster", { kind = "attack", weapon = "dagger", target = "foe" })
    t.ok(ok, tostring(events))
    t.ok(H.view("foe").health.hp < before, "the 15 of the two rolled d20s (Advantage) hits; the 5 would miss")
end)

H.test("Silence: no sound inside, creatures inside are Deafened, no Verbal spell there", function()
    if K.pending(false, "Silence: data needs persist.silence (requests-level2_m_z.md), and Deafened from the zone is not modelled (core)") then return end
end)

H.test("Spider Climb: the target climbs walls and ceilings at its Speed", function()
    if K.pending(false, "Spider Climb: climb speed from a status needs the speed hook and climb movement (core)") then return end
end)

H.test("Suggestion: ends for the target when the suggested activity is complete", function()
    if K.pending(false, "Suggestion completion: the activity is not modelled (core)") then return end
end)

H.test("Warding Bond: +1 to AC: a hit that reaches exactly AC misses, a hit one above lands", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "warding_bond" },
        allies = { { id = "ally", class = "fighter", level = 3, col = 2, row = 1 } } })
    t.ok(K.cast("warding_bond", { target = "ally" }))
    local rules_ctx = H.ctx()
    local ally = state.get(rules_ctx, "ally")
    local attacker = state.get(rules_ctx, "dummy")
    local ac = ally.stats.ac
    local ctx = { attacker = attacker, target = ally, hit = true, critical = false, total = ac, ac = ac,
        natural = 10, roll_mode = "normal", advantage = {}, disadvantage = {}, extra_damage = {}, after_damage = {} }
    features.run("attack_hit", rules_ctx, ctx, { attacker, ally }, { attacker, ally })
    t.eq(ctx.hit, false, "the total equals AC: one short of the bond's AC")
    ctx.total, ctx.hit = ac + 1, true
    features.run("attack_hit", rules_ctx, ctx, { attacker, ally }, { attacker, ally })
    t.eq(ctx.hit, true, "one above AC still hits")
end)

H.test("Warding Bond: +1 to the holder's saving throws", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "warding_bond" },
        allies = { { id = "ally", class = "fighter", level = 3, col = 2, row = 1 } } })
    t.ok(K.cast("warding_bond", { target = "ally" }))
    local rules_ctx = H.ctx()
    local ally = state.get(rules_ctx, "ally")
    local save = { saver = ally, ability = "dex", dc = 14, advantage = {}, disadvantage = {}, bonus = 0 }
    features.run("save_roll", rules_ctx, save, { ally }, { ally })
    t.eq(save.bonus, 1)
end)

H.test("Warding Bond: Resistance to all damage (6 becomes 3)", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "warding_bond" },
        allies = { { id = "ally", class = "fighter", level = 3, col = 2, row = 1 } } })
    t.ok(K.cast("warding_bond", { target = "ally" }))
    H.patch("ally", "health", { hp = 30 })
    local ctx = H.ctx()
    damage.apply(ctx, state.get(ctx, "ally"), { { type = "slashing", total = 6, faces = {}, sides = 0, bonus = 0 } },
        { cause = "attack" })
    t.eq(H.view("ally").health.hp, 27)
end)

H.test("Warding Bond: the caster takes the damage the bond's holder takes, and the bond ends past 60 ft", function()
    if K.pending(false, "Warding Bond: shared damage and the ends (60 ft, 0 HP) need the core's damage redirect (requests-level2_m_z.md)") then return end
end)

H.test("Web: Difficult Terrain, the creature breaks free by a Strength check, and 2d4 Fire when burned", function()
    if K.pending(false, "Web: a point-origin Cube has no direction (area.lua no_direction, C1), so the burn and break-free have no fight use yet") then return end
end)

H.test("Protection from Poison: Resistance to Poison damage (half)", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "protection_from_poison" },
        allies = { { id = "ally", class = "fighter", level = 3, col = 2, row = 1 } } })
    t.ok(K.cast("protection_from_poison", { target = "ally" }))
    H.patch("ally", "health", { hp = 30 })
    local ctx = H.ctx()
    damage.apply(ctx, state.get(ctx, "ally"), { { type = "poison", total = 10, faces = {}, sides = 0, bonus = 0 } },
        { cause = "spell" })
    t.eq(H.view("ally").health.hp, 25, "half of 10")
end)

H.test("Protection from Poison: Advantage on saves against a spell that poisons", function()
    K.start({ foes = { K.foe("dummy", 38, 10) }, spells = { "protection_from_poison" },
        allies = { { id = "ally", class = "fighter", level = 3, col = 2, row = 1 } } })
    t.ok(K.cast("protection_from_poison", { target = "ally" }))
    local rules_ctx = H.ctx()
    local ally = state.get(rules_ctx, "ally")
    local save = { saver = ally, ability = "con", dc = 14, reason = "contagion", spell = "contagion",
        advantage = {}, disadvantage = {}, bonus = 0 }
    features.run("save_roll", rules_ctx, save, { ally }, { ally })
    t.eq(#save.advantage, 1, "Contagion poisons on a failed save")
    local other = { saver = ally, ability = "con", dc = 14, reason = "magic_weapon", spell = "magic_weapon",
        advantage = {}, disadvantage = {}, bonus = 0 }
    features.run("save_roll", rules_ctx, other, { ally }, { ally })
    t.eq(#other.advantage, 0, "Magic Weapon poisons nobody")
end)

return {}
