-- Monster traits shared across bands (rules/features/monsters.lua). Until stat blocks' traits
-- become Stats.features in the core (requests-F.md R1), each test gives the trait to a Bandit
-- (WIS +0, CON +1, DEX +1, 11 HP) by hand.
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")
local features = require("rules.features")
local state = require("rules.state")

local function grant(id, trait, params, uses)
    local view = H.view(id)
    view.stats.features[trait] = params or true
    state.put(view, "stats")
    if uses then
        view.res.uses = view.res.uses or {}
        view.res.uses[trait] = features.use_record(uses, "long")
        state.put(view, "res")
    end
end

H.test("Magic Resistance: Advantage on a save against a spell", function()
    K.start({ spells = { "sacred_flame" }, foes = { K.foe("foe", 6, 1) } })
    grant("foe", "magic_resistance")
    H.rig({ { 4, 4 }, { 3, 18 } })
    local _, events = K.cast("sacred_flame", { target = "foe" })
    local save = H.named(events, "saving_throw")[1]
    t.eq(save.mode, "advantage")
    t.ok(save.success)
    t.eq(H.view("foe").health.hp, 11)
end)

H.test("Magic Resistance: no Advantage on a save that is not against a spell", function()
    K.start({ spells = {}, foes = { K.foe("foe", 6, 1) } })
    grant("foe", "magic_resistance")
    H.rig({ { 5 } })
    local result = require("rules.saves").roll(H.ctx(), H.view("foe"), "con", 10, { reason = "poison" })
    t.eq(result.mode, "normal")
end)

H.test("Legendary Resistance: a failed save becomes a success while a use is left", function()
    K.start({ spells = { "sacred_flame" }, foes = { K.foe("foe", 6, 1) } })
    grant("foe", "legendary_resistance", { uses = 1 }, 1)
    H.rig({ { 4, 4 }, { 2 } })
    local _, events = K.cast("sacred_flame", { target = "foe" })
    t.ok(H.named(events, "saving_throw")[1].success)
    t.eq(#H.named(events, "legendary_resistance"), 1)
    t.eq(H.view("foe").health.hp, 11)
    t.eq(features.left(H.view("foe"), "legendary_resistance"), 0)
end)

H.test("Legendary Resistance: with no use left the failure stands", function()
    K.start({ spells = { "sacred_flame" }, foes = { K.foe("foe", 6, 1) } })
    grant("foe", "legendary_resistance", { uses = 1 }, 1)
    H.rig({ { 4, 4 }, { 2 } })
    K.cast("sacred_flame", { target = "foe" })
    K.next_turn()
    H.rig({ { 4, 4 }, { 2 } })
    local _, events = K.cast("sacred_flame", { target = "foe" })
    t.eq(H.named(events, "saving_throw")[1].success, false)
    t.eq(H.view("foe").health.hp, 3)
end)

H.test("Legendary Resistance: the starting uses come from the trait's X/Day", function()
    local spec = features.get("legendary_resistance").uses({}, { uses = 3, uses_in_lair = 4 })
    t.eq(spec, { max = 3, recharge = "long" })
end)
