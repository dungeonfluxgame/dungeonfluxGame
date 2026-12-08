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

H.test("summons: a spell stat block scales with the slot, form and the caster's numbers", function()
    with_conjure({ kind = "giant_insect", slot = 6, form = "spider", spell = "g_conjure" }, function()
        local ok, events = K.cast("g_conjure", { point = { col = 5, row = 5 } })
        t.ok(ok, tostring(events))
        local view = H.view(H.named(events, "summoned")[1].who)
        local casting = H.view("caster").stats.spellcasting
        t.eq(view.stats.ac, 11 + 6)
        t.eq(view.health.max, 30 + 10 * (6 - 4))
        t.eq(view.stats.multiattack.count, 3)
        t.eq(view.stats.proficiency, H.view("caster").stats.proficiency)
        local jab, bolt
        for _, attack in ipairs(view.stats.attacks) do
            if attack.id == "poison_jab" then jab = attack end
            if attack.id == "web_bolt" then bolt = attack end
        end
        t.eq(jab.to_hit, casting.attack, "the summoner's spell attack")
        t.eq(jab.damage[1].bonus, 3 + 6, "+ the spell's level")
        t.ok(bolt, "the spider's Web Bolt was added")
    end)
    with_conjure({ kind = "giant_insect", slot = 4, form = "dog", spell = "g_conjure" }, function()
        local ok, events = K.cast("g_conjure", { point = { col = 5, row = 5 } })
        t.ok(ok, tostring(events))
        t.eq(#H.named(events, "summoned"), 0, "an unknown form makes nothing")
    end)
end)

H.test("forms: a spell's summon stat block is not a shape", function()
    K.start({ foes = { K.foe("a", 5, 1) } })
    local ctx = H.ctx()
    t.eq(select(2, require("rules.forms").assume(ctx, state.get(ctx, "caster"), "animated_object", {})), "not_a_shape")
end)

H.test("summons: a spell token cannot be targeted and takes no turn; the caster commands it", function()
    local monsters = require("data.monsters")
    monsters.g_blade = { name = "Blade", size = "medium", creature_type = "construct", ac = 10, speed = 0,
        initiative = 0, abilities = { str = 10, dex = 10, con = 10, int = 1, wis = 1, cha = 1 },
        saves = { str = 0, dex = 0, con = 0, int = 0, wis = 0, cha = 0 }, cr = "0", xp = 0, attacks = {},
        token = { cost = "bonus_action" } }
    data.g_weapon = { id = "g_weapon", name = "Weapon", level = 2, school = "evocation", page = 1, cast = "bonus_action",
        components = { "v", "s" }, duration = "1_minute", range = 60, duration_rounds = 10, attack = "melee",
        damage = { { dice = { 1, 8 }, type = "force", add_modifier = true } },
        token = { cost = "bonus_action", move = 20 } }
    effects.g_weapon = { target = "point", resolve = function(ctx, caster, spell, slot, plan)
        summons.create(ctx, caster, { kind = "g_blade", at = plan.point, spell = spell.id, slot = slot, rounds = 10 })
    end }
    local ok, err = pcall(function()
        K.start({ spells = { "g_weapon" }, foes = { K.foe("a", 6, 1) } })
        local ok2, events = K.cast("g_weapon", { point = { col = 3, row = 1 } })
        t.ok(ok2, tostring(events))
        local token = H.named(events, "summoned")[1].who
        local order = state.turn().order
        for _, id in ipairs(order) do t.ok(id ~= token, "no turn of its own") end
        local ctx = H.ctx()
        t.eq(select(2, require("rules.spells").valid_target(ctx, state.get(ctx, "caster"), data.g_weapon, state.get(ctx, token))), "not_targetable")
        K.next_turn()
        H.rig({ { 15 }, { 4 } })
        local ok3, why = K.cast("g_weapon", { token_command = true, target = "a" })
        t.ok(ok3, tostring(why))
        t.ok(H.view("a").health.hp < 11, "the token hit")
        t.eq(H.view("caster").res.bonus_action, 0)
        t.eq(select(2, K.cast("g_weapon", { token_command = true, target = "a" })), "no_bonus_action")
    end)
    monsters.g_blade, data.g_weapon, effects.g_weapon = nil, nil, nil
    if not ok then error(err, 0) end
end)

local function with_token_spell(token_fields, spell_token, fn)
    local monsters = require("data.monsters")
    monsters.g_obj = { name = "Object", size = "large", creature_type = "construct", ac = 10, speed = 0,
        initiative = 0, abilities = { str = 10, dex = 10, con = 10, int = 1, wis = 1, cha = 1 },
        saves = { str = 0, dex = 0, con = 0, int = 0, wis = 0, cha = 0 }, cr = "0", xp = 0, attacks = {},
        token = token_fields }
    data.g_tok = { id = "g_tok", name = "Tok", level = 2, school = "evocation", page = 1, cast = "bonus_action",
        components = { "v", "s" }, duration = "1_minute", range = 60, duration_rounds = 10, attack = "melee",
        damage = { { dice = { 1, 8 }, type = "force" } }, token = spell_token }
    effects.g_tok = { target = "point", resolve = function(ctx, caster, spell, slot, plan)
        summons.create(ctx, caster, { kind = "g_obj", at = plan.point, spell = spell.id, slot = slot, rounds = 10 })
    end }
    local ok, err = pcall(function()
        K.start({ spells = { "g_tok" }, foes = { K.foe("a", 6, 1) } })
        fn()
    end)
    monsters.g_obj, data.g_tok, effects.g_tok = nil, nil, nil
    if not ok then error(err, 0) end
end

H.test("summons: a targetable token (Arcane Hand) has the caster's maximum Hit Points and its own AC", function()
    with_token_spell({ targetable = true, ac = 20, hp = "caster_max" }, { cost = "bonus_action", move = 60 }, function()
        local ok, events = K.cast("g_tok", { point = { col = 3, row = 1 } })
        t.ok(ok, tostring(events))
        local id = H.named(events, "summoned")[1].who
        local view = H.view(id)
        t.eq(view.health.max, H.view("caster").health.max)
        t.eq(view.stats.ac, 20)
        local ctx = H.ctx()
        t.ok(require("rules.spells").valid_target(ctx, state.get(ctx, "a"), data.g_tok, state.get(ctx, id)) ~= nil)
        for _, other in ipairs(state.turn().order) do t.ok(other ~= id, "still no turn") end
    end)
end)

H.test("summons: a token's move can be a multiple of the caster's Speed, or absent", function()
    with_token_spell({}, { cost = "bonus_action", move = { speed_multiple = 2 } }, function()
        t.ok(K.cast("g_tok", { point = { col = 2, row = 1 } }))
        K.next_turn()
        H.rig({ { 15 }, { 4 } })
        t.ok(K.cast("g_tok", { token_command = true, target = "a" }), "twice the caster's Speed reaches")
    end)
    with_token_spell({}, { cost = "bonus_action" }, function()
        t.ok(K.cast("g_tok", { point = { col = 3, row = 1 } }))
        K.next_turn()
        H.rig({ { 15 }, { 4 } })
        local ok = K.cast("g_tok", { token_command = true, target = "a" })
        t.ok(ok)
        local token = require("rules.summons").of(H.ctx(), H.view("caster"), "g_tok")[1]
        t.eq(token.pos, { col = 3, row = 1 }, "it did not move")
    end)
end)

H.test("summons: a token with cost none is never commanded and nothing is charged", function()
    with_token_spell({}, { cost = "none" }, function()
        t.ok(K.cast("g_tok", { point = { col = 3, row = 1 } }))
        K.next_turn()
        local bonus = H.view("caster").res.bonus_action
        t.eq(select(2, K.cast("g_tok", { token_command = true, target = "a" })), "token_not_commanded")
        t.eq(H.view("caster").res.bonus_action, bonus)
    end)
end)

H.test("summons: a token command is refused the turn the token was made, and picks the free square that costs the least", function()
    with_token_spell({}, { cost = "bonus_action", move = 30 }, function()
        t.ok(K.cast("g_tok", { point = { col = 3, row = 1 } }))
        t.eq(select(2, K.cast("g_tok", { token_command = true, target = "a" })), "token_made_this_turn")
        K.next_turn()
        t.ok(H.find(require("rules").legal_actions("caster"), { kind = "cast", token_command = true, target = "a" }) ~= nil)
        H.rig({ { 15 }, { 4 } })
        t.ok(K.cast("g_tok", { token_command = true, target = "a" }))
        local token = require("rules.summons").of(H.ctx(), H.view("caster"), "g_tok")[1]
        t.eq(token.pos, { col = 5, row = 0 } , "the nearest square beside the target (row 0 beats row 1 on ties of the scan)")
    end)
end)

H.test("summons: a token whose spell says strike = false only moves, to a point", function()
    with_token_spell({}, { cost = "action", move = 30, strike = false }, function()
        t.ok(K.cast("g_tok", { point = { col = 3, row = 1 } }))
        K.next_turn()
        t.eq(select(2, K.cast("g_tok", { token_command = true, point = { col = 12, row = 1 } })), "too_far")
        t.ok(K.cast("g_tok", { token_command = true, point = { col = 8, row = 2 } }))
        t.eq(require("rules.summons").of(H.ctx(), H.view("caster"), "g_tok")[1].pos, { col = 8, row = 2 })
        t.eq(H.view("a").health.hp, 11, "no attack")
    end)
end)
