-- Summoned creatures (rules/summons.lua): they join the caster's side, act right after the caster,
-- and end with its Concentration or their duration.
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")
local rules = require("rules")
local state = require("rules.state")
local summons = require("rules.summons")
local effects = require("rules.spells.all")
local data = require("data.spells")

local function with_conjure(spec, fn)
    data.g_conjure = { id = "g_conjure", name = "Conjure", level = 3, school = "conjuration", page = 1, cast = "action",
        components = { "v", "s" }, duration = "10_minutes", range = 60, concentration = spec.concentration,
        duration_rounds = 100 }
    effects.g_conjure = { target = "point", resolve = function(ctx, caster, _, _, plan)
        local made = {}
        for key, value in pairs(spec) do made[key] = value end
        made.at, made.spell = plan.point, "g_conjure"
        summons.create(ctx, caster, made)
    end }
    local ok, err = pcall(function()
        K.start({ spells = { "g_conjure" }, foes = { K.foe("a", 12, 1) } })
        fn()
    end)
    data.g_conjure, effects.g_conjure = nil, nil
    if not ok then error(err, 0) end
end

H.test("summons: they appear on the nearest free squares, on the caster's side, with the summoned status", function()
    with_conjure({ kind = "boar", count = 3, concentration = true }, function()
        local ok, events = K.cast("g_conjure", { point = { col = 5, row = 5 } })
        t.ok(ok, tostring(events))
        local made = H.named(events, "summoned")
        t.eq(#made, 3)
        local seen = {}
        for _, event in ipairs(made) do
            local view = H.view(event.who)
            t.eq(view.info.side, "heroes")
            t.eq(view.info.summoner, "caster")
            t.ok(view.conditions.summoned.instances[1].concentration == "caster")
            seen[view.pos.col .. "," .. view.pos.row] = true
        end
        local count = 0
        for _ in pairs(seen) do count = count + 1 end
        t.eq(count, 3, "three different squares")
        t.ok(seen["5,5"], "the first one stands on the point")
    end)
end)

H.test("summons: each takes its turn right after the caster, before the next creature", function()
    with_conjure({ kind = "boar", count = 2, concentration = true }, function()
        t.ok(K.cast("g_conjure", { point = { col = 5, row = 5 } }))
        local order = state.turn().order
        local at = nil
        for index, id in ipairs(order) do
            if id == "caster" then at = index end
        end
        t.eq(order[at + 1], "caster/boar1")
        t.eq(order[at + 2], "caster/boar2")
        t.ok(rules.end_turn("caster"))
        t.eq(state.turn().active, "caster/boar1")
        t.eq(H.view("caster/boar1").res.action, 1, "its own turn started")
        t.ok(rules.end_turn("caster/boar1"))
        t.eq(state.turn().active, "caster/boar2")
    end)
end)

H.test("summons: they end with the caster's Concentration, and their turns pass", function()
    with_conjure({ kind = "boar", count = 2, concentration = true }, function()
        t.ok(K.cast("g_conjure", { point = { col = 5, row = 5 } }))
        require("rules.concentration").stop(H.ctx(), H.view("caster"), "test")
        local ok, events = rules.end_turn("caster")
        t.ok(ok)
        t.eq(#H.named(events, "summon_ended"), 2)
        t.ok(H.view("caster/boar1").conditions.dead)
        t.ok(H.view("caster/boar2").conditions.dead)
        t.eq(state.turn().active, "a", "the dead summons' turns pass at once")
    end)
end)

H.test("summons: without Concentration they last the rounds the spell says", function()
    with_conjure({ kind = "boar", count = 1, rounds = 2 }, function()
        t.ok(K.cast("g_conjure", { point = { col = 5, row = 5 } }))
        t.eq(H.view("caster/boar1").conditions.summoned.instances[1].ends.turn, H.view("caster").res.turn_count + 2)
        for _ = 1, 2 do
            rules.end_turn("caster")
            while state.turn().active ~= "caster" do rules.end_turn(state.turn().active) end
        end
        t.ok(H.view("caster/boar1").conditions.dead, "gone at the start of the caster's second next turn")
    end)
end)

H.test("summons: a stat block the spell adjusts (Hit Points, AC, name)", function()
    with_conjure({ kind = "boar", count = 1, overrides = { hp = 60, ac = 17, name = "Spirit" } }, function()
        t.ok(K.cast("g_conjure", { point = { col = 5, row = 5 } }))
        local view = H.view("caster/boar1")
        t.eq(view.health.max, 60)
        t.eq(view.stats.ac, 17)
        t.eq(view.info.name, "Spirit")
        t.eq(#summons.of(H.ctx(), H.view("caster")), 1)
    end)
end)

H.test("summons: on its turn a summon can attack the caster's foe", function()
    with_conjure({ kind = "boar", count = 1, concentration = true }, function()
        t.ok(K.cast("g_conjure", { point = { col = 11, row = 1 } }))
        local ok = rules.end_turn("caster")
        t.ok(ok)
        local boar = H.view("caster/boar1")
        t.eq(state.turn().active, boar.id)
        H.rig({ { 15 }, { 4 } })
        local actions = rules.legal_actions(boar.id)
        local attack = H.find(actions, { kind = "attack", target = "a" })
        t.ok(attack, "the boar can attack the foe")
    end)
end)
