-- Level 9 spells (data/spells/level9.lua, effects rules/spells/level9.lua). Caster: spell attack +6,
-- DC 14, modifier +3, character level 5, one 9th-level slot. Foes are Bandits (AC 12, 11 HP, DEX +1,
-- CON +1, WIS +0) unless named; an Ogre (68 HP, DEX -1, WIS -2).
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")
local rules = require("rules")
local state = require("rules.state")
local data = require("data.monsters")

t.grid({ cols = 135, rows = 3 })

local function faces(count, value)
    local out = {}
    for index = 1, count do out[index] = value end
    return out
end

H.test("level9 data: every spell has its fields and something that resolves it", function()
    t.eq(K.check_slice("level9", { "gate", "prismatic_wall" }), {})
end)

H.test("Weird: a failed WIS save takes 10d10 Psychic and Frightens the creature; the far foe is outside", function()
    K.start({ spells = { "weird" }, foes = { K.foe("a", 9, 1), K.foe("far", 20, 1) } })
    H.rig({ faces(10, 1), { 5 } })
    local ok, events = K.cast("weird", { point = { col = 9, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "saving_throw"), 1, "far is 55 ft from the point, outside the 30-ft Sphere")
    t.eq(H.view("a").health.hp, 1, "11 - 10 (5 fails against 14)")
    t.ok(H.view("a").conditions.frightened, "Frightened for the duration")
    t.eq(H.view("far").health.hp, 11)
    t.eq(H.view("caster").res.slots[9], 0, "the 9th-level slot is spent")
end)

H.test("Weird: a successful save takes half the Psychic damage and is not Frightened", function()
    K.start({ spells = { "weird" }, foes = { K.foe("a", 9, 1) } })
    H.rig({ faces(10, 1), { 15 } })
    t.ok(K.cast("weird", { point = { col = 9, row = 1 } }))
    t.eq(H.view("a").health.hp, 6, "10 halved is 5")
    t.eq(H.view("a").conditions.frightened, nil)
end)

H.test("Weird: the point must be within 120 ft; nothing is spent", function()
    K.start({ spells = { "weird" }, foes = { K.foe("a", 26, 1) } })
    local ok, reason = K.cast("weird", { point = { col = 26, row = 1 } })
    t.eq(ok, false)
    t.eq(reason, "out_of_range", "125 ft from the caster")
    t.eq(H.view("caster").res.slots[9], 1)
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Storm of Vengeance: a CON save or 2d6 Thunder and Deafened for each creature under the cloud", function()
    K.start({ spells = { "storm_of_vengeance" }, foes = { K.foe("a", 72, 1) } })
    H.rig({ { 3, 4 }, { 5 } })
    local ok, events = K.cast("storm_of_vengeance", { point = { col = 70, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 11 - 7, "5 + CON +1 = 6 fails (< 14)")
    t.ok(H.view("a").conditions.deafened, "Deafened for the duration")
    t.eq(H.view("caster").res.slots[9], 0)
end)

H.test("Storm of Vengeance: a creature 310 ft from the point is outside the 300-ft cloud", function()
    K.start({ spells = { "storm_of_vengeance" }, foes = { K.foe("near", 72, 1), K.foe("far", 132, 1) } })
    H.rig({ { 3, 4 }, { 5 } })
    local ok, events = K.cast("storm_of_vengeance", { point = { col = 70, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "saving_throw"), 1, "only the near foe is saved against")
    t.eq(H.view("far").health.hp, 11)
    t.eq(H.view("far").conditions.deafened, nil)
end)

H.test("Storm of Vengeance: a second cast in the same turn is refused: the action is spent", function()
    K.start({ spells = { "storm_of_vengeance" }, foes = { K.foe("a", 72, 1) } })
    H.rig({ { 3, 4 }, { 5 } })
    t.ok(K.cast("storm_of_vengeance", { point = { col = 70, row = 1 } }))
    t.eq(select(2, K.cast("storm_of_vengeance", { point = { col = 70, row = 1 } })), "no_action")
    t.eq(H.view("caster").res.slots[9], 0, "one 9th-level slot only")
end)

H.test("Meteor Swarm: four 40-ft Spheres; a DEX save halves 20d6 Fire and 20d6 Bludgeoning; a creature in two is hit once", function()
    K.start({ spells = { "meteor_swarm" }, foes = { K.foe("a", 32, 1, "ogre"), K.foe("b", 60, 1, "ogre"),
        K.foe("c", 120, 1, "ogre") } })
    H.rig({ faces(20, 1), faces(20, 1), { 10 }, { 15 } })
    local ok, events = K.cast("meteor_swarm", { points = { { col = 30, row = 1 }, { col = 34, row = 1 },
        { col = 60, row = 1 }, { col = 100, row = 1 } } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "saving_throw"), 2, "a is in two Spheres: one save")
    t.eq(H.view("a").health.hp, 68 - 40, "10 fails DEX -1: full 20 + 20")
    t.eq(H.view("b").health.hp, 68 - 20, "15 saves: half of each part")
    t.eq(H.view("c").health.hp, 68, "outside every Sphere")
end)

H.test("Meteor Swarm: exactly four points; the wrong count is refused", function()
    K.start({ spells = { "meteor_swarm" }, foes = { K.foe("a", 32, 1, "ogre") } })
    t.eq(select(2, K.cast("meteor_swarm", { points = { { col = 30, row = 1 }, { col = 34, row = 1 } } })),
        "wrong_point_count")
    t.eq(H.view("caster").res.slots[9], 1, "nothing spent")
end)

H.test("Power Word Kill: a creature at 100 Hit Points or fewer dies outright", function()
    K.start({ spells = { "power_word_kill" }, foes = { K.foe("low", 6, 1) } })
    t.ok(K.cast("power_word_kill", { target = "low" }))
    t.ok(H.view("low").conditions.dead)
    t.eq(H.view("low").health.hp, 0)
end)

H.test("Power Word Kill: above 100 Hit Points it takes 12d12 Psychic and lives", function()
    K.start({ spells = { "power_word_kill" }, foes = { K.foe("high", 6, 1, "ogre") } })
    H.patch("high", "health", { hp = 101, max = 101 })
    H.rig({ faces(12, 5) })
    t.ok(K.cast("power_word_kill", { target = "high" }))
    t.eq(H.view("high").health.hp, 101 - 60)
    t.eq(H.view("high").conditions.dead, nil)
end)

H.test("Power Word Kill: 60 ft range; 65 ft is refused and nothing is spent", function()
    K.start({ spells = { "power_word_kill" }, foes = { K.foe("far", 14, 1) } })
    t.eq(select(2, K.cast("power_word_kill", { target = "far" })), "out_of_range")
    t.eq(H.view("caster").res.slots[9], 1)
end)

H.test("Power Word Heal: all Hit Points back; Stunned and Poisoned end, Blinded stays", function()
    K.start({ spells = { "power_word_heal" }, allies = { { id = "pal", class = "fighter", level = 1, col = 3, row = 1 } } })
    H.patch("pal", "health", { hp = 2 })
    H.give("pal", "stunned")
    H.give("pal", "poisoned")
    H.give("pal", "blinded")
    t.ok(K.cast("power_word_heal", { target = "pal" }))
    t.eq(H.view("pal").health.hp, H.view("pal").health.max)
    t.eq(H.view("pal").conditions.stunned, nil)
    t.eq(H.view("pal").conditions.poisoned, nil)
    t.ok(H.view("pal").conditions.blinded, "not one of the five conditions")
end)

H.test("Power Word Heal: 60 ft range; a creature 65 ft away is refused", function()
    K.start({ spells = { "power_word_heal" }, allies = { { id = "pal", class = "fighter", level = 1, col = 14, row = 1 } } })
    t.eq(select(2, K.cast("power_word_heal", { target = "pal" })), "out_of_range")
end)

H.test("Mass Heal: 700 Hit Points split as chosen; Blinded, Deafened and Poisoned end on each healed creature", function()
    K.start({ spells = { "mass_heal" }, allies = { { id = "b", class = "fighter", level = 1, col = 3, row = 1 },
        { id = "c", class = "fighter", level = 1, col = 4, row = 1 } } })
    H.patch("b", "health", { hp = 2, max = 30 })
    H.patch("c", "health", { hp = 1, max = 30 })
    H.give("b", "blinded")
    H.give("b", "poisoned")
    local ok, events = K.cast("mass_heal", { heals = { { target = "b", amount = 5 }, { target = "c", amount = 4 } } })
    t.ok(ok, tostring(events))
    t.eq(H.view("b").health.hp, 7)
    t.eq(H.view("c").health.hp, 5)
    t.eq(H.view("b").conditions.blinded, nil)
    t.eq(H.view("b").conditions.poisoned, nil)
end)

H.test("Mass Heal: more than 700 in total is refused; a creature 65 ft away is refused", function()
    K.start({ spells = { "mass_heal" }, allies = { { id = "b", class = "fighter", level = 1, col = 3, row = 1 },
        { id = "far", class = "fighter", level = 1, col = 14, row = 1 } } })
    t.eq(select(2, K.cast("mass_heal", { heals = { { target = "b", amount = 400 }, { target = "far", amount = 301 } } })),
        "over_total")
    t.eq(select(2, K.cast("mass_heal", { heals = { { target = "far", amount = 5 } } })), "out_of_range")
end)

H.test("Shapechange: a CR 5 form replaces the stat block; its Hit Points are Temporary Hit Points", function()
    K.start({ spells = { "shapechange" } })
    local before = H.view("caster").health.hp
    local ok, events = K.cast("shapechange", { form = "bulette" })
    t.ok(ok, tostring(events))
    t.eq(H.view("caster").stats.ref, "bulette")
    t.eq(H.view("caster").health.temp, data.bulette.hp, "the form's Hit Points as Temporary Hit Points")
    t.eq(H.view("caster").health.hp, before, "its own Hit Points wait under them")
    t.ok(H.view("caster").stats.spellcasting, "the Spellcasting feature is kept")
    t.eq(H.view("caster").res.slots[9], 0)
    t.ok(H.view("caster").conditions.shapechanged)
end)

H.test("Shapechange: Concentration ends the form; the caster is itself again", function()
    K.start({ spells = { "shapechange" } })
    t.ok(K.cast("shapechange", { form = "bulette" }))
    require("rules.concentration").stop(H.ctx(), H.view("caster"), "test")
    t.ok(rules.end_turn("caster"))
    t.eq(H.view("caster").res.form, nil)
    t.eq(H.view("caster").conditions.shapechanged, nil)
end)

H.test("Shapechange: a form above the caster's level, or a Construct, is refused; nothing is spent", function()
    K.start({ spells = { "shapechange" } })
    t.eq(select(2, K.cast("shapechange", { form = "aboleth" })), "form_cr_too_high", "CR 10 above level 5")
    t.eq(select(2, K.cast("shapechange", { form = "animated_flying_sword" })), "form_not_allowed")
    t.eq(H.view("caster").res.slots[9], 1)
    t.eq(H.view("caster").stats.ref, nil)
end)

H.test("True Polymorph: a failed WIS save turns the ogre into a boar; the boar's Hit Points are Temporary", function()
    K.start({ spells = { "true_polymorph" }, foes = { K.foe("a", 6, 1, "ogre") } })
    local before = H.view("a").health.hp
    H.rig({ { 5 } })
    local ok, events = K.cast("true_polymorph", { target = "a", form = "boar" })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").stats.ref, "boar")
    t.eq(H.view("a").health.temp, data.boar.hp)
    t.eq(H.view("a").health.hp, before, "its own Hit Points stay")
    t.eq(H.view("caster").res.slots[9], 0)
end)

H.test("True Polymorph: a WIS save that succeeds refuses it; the ogre keeps its form", function()
    K.start({ spells = { "true_polymorph" }, foes = { K.foe("a", 6, 1, "ogre") } })
    H.rig({ { 18 } })
    t.ok(K.cast("true_polymorph", { target = "a", form = "boar" }))
    t.eq(H.view("a").stats.ref, "ogre")
    t.eq(H.view("a").health.temp, 0)
end)

H.test("True Polymorph: 30 ft range; a creature 35 ft away is refused; a form above its CR is refused", function()
    K.start({ spells = { "true_polymorph" }, foes = { K.foe("far", 8, 1, "ogre"), K.foe("bandit", 6, 1) } })
    t.eq(select(2, K.cast("true_polymorph", { target = "far", form = "boar" })), "out_of_range", "35 ft")
    t.eq(select(2, K.cast("true_polymorph", { target = "bandit", form = "ogre" })), "form_cr_too_high",
        "a Bandit (CR 1/8) cannot become an Ogre (CR 2)")
    t.eq(H.view("caster").res.slots[9], 1, "nothing spent")
end)

H.test("Wish: duplicates Fireball at 3rd level with no slot, components or preparation", function()
    K.start({ spells = { "wish" }, foes = { K.foe("a", 9, 1) } })
    H.rig({ faces(8, 1), { 5 } })
    local ok, events = K.cast("wish", { duplicate = { spell = "fireball", point = { col = 9, row = 1 } } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 11 - 8, "8d6 of 1s; the Bandit fails its DEX save")
    t.eq(H.view("caster").res.slots[9], 0, "Wish takes its own 9th-level slot")
    t.eq(H.view("caster").res.slots[3], 3, "the duplicate takes no slot")
end)

H.test("Wish: a duplicate of a spell above 8th level, or a listed effect, is refused; nothing is spent", function()
    K.start({ spells = { "wish" } })
    t.eq(select(2, K.cast("wish", { duplicate = { spell = "meteor_swarm",
        points = { { col = 30, row = 1 }, { col = 34, row = 1 }, { col = 60, row = 1 }, { col = 100, row = 1 } } } })),
        "spell_too_high")
    t.eq(select(2, K.cast("wish", {})), "wish_effect_unsupported", "listed effects wait on their stress")
    t.eq(select(2, K.cast("wish", { duplicate = { spell = "fireball" } })), "no_point", "a duplicate that cannot be cast")
    t.eq(H.view("caster").res.slots[9], 1)
    t.eq(H.view("caster").res.action, 1)
end)

-- Waiting on core hooks (requests-level9.md): each is refused until the hook exists.
H.test("Gate: a portal to another plane for 1 minute, a creature may come through", function()
    if K.pending(false, "Gate: portal and planar transport (core hook, requests-level9.md)") then return end
end)

H.test("Gate: refused as unsupported until the portal hook exists; nothing is spent", function()
    K.start({ spells = { "gate" }, foes = { K.foe("a", 9, 1) } })
    t.eq(select(2, K.cast("gate", { point = { col = 9, row = 1 } })), "unsupported_spell")
    t.eq(H.view("caster").res.slots[9], 1)
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Prismatic Wall: layers and the Blinded aura wait on core hooks; refused, nothing is spent", function()
    K.start({ spells = { "prismatic_wall" }, foes = { K.foe("a", 9, 1) } })
    t.eq(select(2, K.cast("prismatic_wall", { point = { col = 9, row = 1 } })), "unsupported_spell")
    t.eq(H.view("caster").res.slots[9], 1)
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Prismatic Wall: a layered wall for 10 minutes; each layer's save", function()
    if K.pending(false, "Prismatic Wall: seven layers with their own saves (requests-level9.md)") then return end
end)

H.test("Time Stop: 1d4 + 1 more turns of the caster alone; casting at a creature ends it and the turns", function()
    K.start({ spells = { "time_stop", "fire_bolt" }, foes = { K.foe("a", 9, 1) } })
    H.rig({ { 3 } })
    local ok, events = K.cast("time_stop")
    t.ok(ok, tostring(events))
    t.ok(H.view("caster").conditions.time_stop)
    t.eq(#H.named(events, "extra_turns"), 1)
    local order = state.turn().order
    local copies = 0
    for _, id in ipairs(order) do if id == "caster" then copies = copies + 1 end end
    t.eq(copies, 5, "its turn and 4 more")
    rules.end_turn("caster")
    t.eq(state.turn().active, "caster", "nobody else acts")
    H.rig({ { 15 }, { 3, 3 } })
    t.ok(K.cast("fire_bolt", { target = "a" }))
    t.eq(H.view("caster").conditions.time_stop, nil, "affecting a creature ends the spell")
    copies = 0
    for _, id in ipairs(state.turn().order) do if id == "caster" then copies = copies + 1 end end
    t.eq(copies, 2, "the extra turns that were left are gone")
end)

H.test("Time Stop: moving over 1,000 ft from the cast point ends it", function()
    K.start({ spells = { "time_stop" } })
    H.rig({ { 1 } })
    t.ok(K.cast("time_stop"))
    local ctx = H.ctx()
    local caster = state.get(ctx, "caster")
    caster.pos.col = caster.pos.col + 201
    require("rules.spells").guardian_entered(ctx, caster, { col = caster.pos.col - 1, row = caster.pos.row })
    t.eq(H.view("caster").conditions.time_stop, nil)
end)

H.test("Time Stop: a weapon attack on another creature ends it", function()
    if K.pending(false, "Time Stop: weapon attacks do not call spells.break_time_stop (core attack, requests-level9.md)") then return end
end)

H.test("True Polymorph: an object into a creature (CR 9 or lower, Friendly, takes its turns after yours)", function()
    if K.pending(false, "True Polymorph: object forms (requests-level9.md)") then return end
end)

H.test("Wish: the listed effects and their stress (1d10 Necrotic per spell level, Strength 3)", function()
    if K.pending(false, "Wish: listed effects not implemented; stress needs a Long Rest timer (requests-level9.md)") then return end
end)
