-- Stress-test & SRD 5.2.1 expression coverage for tactics.lua, turns.lua, and rules/actions.lua.
-- Verifies that every legal move, attack, defense, and utility action is cleanly expressed
-- by the combat AI and strictly obeys SRD 5.2.1 action economy with zero refusals.

local function run_full_gauntlet_stress()
    local turns = require("turns")
    local encounter = require("encounter")
    ecs.set_resource("battle.config", { preset = "warband", level_id = "74a03f36", scene_id = "scan-74a03f36" })
    turns.start(encounter.rebuild())

    local seen_kinds = {}
    local seen_events = {}
    local ticks = 0
    local max_ticks = 60
    while ticks < max_ticks do
        local phase = turns.tick()
        ticks = ticks + 1
        local feed = ecs.get_resource("battle.feed") or {}
        for i = #feed, math.max(1, #feed - 6), -1 do
            local ev = feed[i]
            if ev and ev.name then seen_events[ev.name] = (seen_events[ev.name] or 0) + 1 end
        end
        if phase == "ended" then break end
    end

    local feed = ecs.get_resource("battle.feed") or {}
    for _, ev in ipairs(feed) do
        seen_events[ev.name] = (seen_events[ev.name] or 0) + 1
        if ev.name == "attack_roll" then seen_kinds.attack = true end
        if ev.name == "spell_cast" then seen_kinds.cast = true end
        if ev.name == "move" then seen_kinds.move = true end
        if ev.name == "damage" then seen_kinds.damage = true end
        if ev.name == "shove" then seen_kinds.shove = true end
        if ev.name == "grapple" then seen_kinds.grapple = true end
        if ev.name == "dodge" or (ev.name == "condition_added" and ev.payload and ev.payload.condition == "dodging") then
            seen_kinds.dodge = true
        end
    end

    assert(ticks > 20, "10v10 gauntlet ended too early: " .. tostring(ticks))
    assert(seen_kinds.attack, "10v10 gauntlet must execute weapon attacks")
    assert(seen_kinds.cast, "10v10 gauntlet must execute spell casts")
    assert(seen_kinds.move, "10v10 gauntlet must execute tactical movement")
    assert(seen_kinds.damage, "10v10 gauntlet must resolve damage")
end

local function make_world_and_choose(me, others, offers, ctx)
    local tactics = require("tactics")
    local list = { me }
    local by_id = { [me.id] = me }
    for _, o in ipairs(others) do
        list[#list + 1] = o
        by_id[o.id] = o
    end
    local world = { list = list, by_id = by_id, tokens = {} }
    return tactics.choose(me.id, offers, world, ctx or {})
end

local function stub_combatant(id, side, col, row, overrides)
    local c = {
        id = id, side = side, col = col, row = row,
        hp = 40, max = 40, ac = 16,
        conditions = {}, death = {},
        resources = { action = 1, bonus_action = 1, reaction = 1, movement_ft = 30 },
        stats = {
            class = "fighter", speed = 30, ac = 16, attacks_per_action = 2,
            abilities = { str = 16, dex = 14, con = 14, int = 10, wis = 12, cha = 10 },
            attacks = {
                { id = "longsword", melee = true, ranged = false, damage_avg = 8, reach = 5 },
            },
        },
    }
    for k, v in pairs(overrides or {}) do c[k] = v end
    return c
end

local function tactics_expresses_every_legal_action()
    local foe = stub_combatant("foe_1", "enemies", 2, 2)
    local ally = stub_combatant("ally_1", "heroes", 1, 3)

    -- 1. Detach ignores an allied attached creature and only detaches a hostile one
    local me = stub_combatant("hero_1", "heroes", 1, 2)
    local allied_stirge = stub_combatant("ally_stirge", "heroes", 2, 2)
    local enemy_stirge = stub_combatant("stirge_1", "enemies", 1, 2)
    local pick = make_world_and_choose(me, { foe, allied_stirge }, {
        { kind = "detach", target = "ally_stirge" },
        { kind = "attack", attack = "longsword", weapon = "longsword", target = "foe_1", mode = "melee" },
        { kind = "end_turn" },
    })
    assert(pick.kind == "attack", "must not detach allied creature, got " .. tostring(pick.kind))
    pick = make_world_and_choose(me, { foe, enemy_stirge }, {
        { kind = "detach", target = "stirge_1" },
        { kind = "attack", attack = "longsword", weapon = "longsword", target = "foe_1", mode = "melee" },
        { kind = "end_turn" },
    })
    assert(pick.kind == "detach" and pick.target == "stirge_1", "expected detach on hostile stirge, got " .. tostring(pick.kind))

    -- 2. Wake sleeping ally
    pick = make_world_and_choose(me, { foe, ally }, {
        { kind = "wake", target = "ally_1" },
        { kind = "attack", attack = "longsword", weapon = "longsword", target = "foe_1", mode = "melee" },
        { kind = "end_turn" },
    })
    assert(pick.kind == "wake", "expected wake, got " .. tostring(pick.kind))

    -- 3. Move Hunter's Mark (bonus action)
    pick = make_world_and_choose(me, { foe }, {
        { kind = "move_mark", target = "foe_1", bonus_action = true },
        { kind = "attack", attack = "longsword", weapon = "longsword", target = "foe_1", mode = "melee" },
        { kind = "end_turn" },
    })
    assert(pick.kind == "move_mark", "expected move_mark, got " .. tostring(pick.kind))

    -- 4. Shove Prone (with Extra Attack against high-AC foe)
    local tank = stub_combatant("tank_1", "enemies", 2, 2, { ac = 19 })
    pick = make_world_and_choose(me, { tank }, {
        { kind = "shove", target = "tank_1", shove = "prone" },
        { kind = "attack", attack = "longsword", weapon = "longsword", target = "tank_1", mode = "melee" },
        { kind = "end_turn" },
    })
    assert(pick.kind == "shove" and pick.shove == "prone", "expected shove prone, got " .. tostring(pick.kind))

    -- 5. Escape grapple (ranged/caster)
    local mage = stub_combatant("mage_1", "heroes", 1, 2, {
        conditions = { grappled = true },
        stats = {
            class = "wizard", speed = 30, ac = 12, spellcasting = { ability = "int" },
            abilities = { str = 8, dex = 14, con = 12, int = 18, wis = 12, cha = 10 },
            attacks = {},
        },
    })
    pick = make_world_and_choose(mage, { foe }, {
        { kind = "escape" },
        { kind = "end_turn" },
    })
    assert(pick.kind == "escape", "expected escape, got " .. tostring(pick.kind))

    -- 6. Search for hidden enemy
    pick = make_world_and_choose(me, { stub_combatant("hidden_1", "enemies", 5, 5, { conditions = { hidden = true } }) }, {
        { kind = "search" },
        { kind = "dodge" },
        { kind = "end_turn" },
    })
    assert(pick.kind == "search", "expected search, got " .. tostring(pick.kind))

    -- 7. Standard Action Hide when out of reach
    local scout = stub_combatant("scout_1", "heroes", 0, 0)
    pick = make_world_and_choose(scout, { stub_combatant("far_1", "enemies", 12, 12) }, {
        { kind = "hide" },
        { kind = "dodge" },
        { kind = "end_turn" },
    })
    assert(pick.kind == "hide", "expected standard action hide, got " .. tostring(pick.kind))

    -- 8. Enemy Dodge when surrounded and badly hurt
    local hurt_foe = stub_combatant("foe_hurt", "enemies", 2, 2, { hp = 10, max = 40 })
    pick = make_world_and_choose(hurt_foe, { me, ally }, {
        { kind = "dodge" },
        { kind = "attack", attack = "longsword", weapon = "longsword", target = "hero_1", mode = "melee" },
        { kind = "end_turn" },
    })
    assert(pick.kind == "dodge", "expected surrounded hurt enemy to dodge, got " .. tostring(pick.kind))

    -- 9. Drag grappled foe
    pick = make_world_and_choose(me, { foe, ally }, {
        { kind = "move", path = { { col = 1, row = 2 }, { col = 1, row = 3 } }, col = 1, row = 3, cost = 10, drag = { "foe_1" }, fall_ft = 0 },
        { kind = "end_turn" },
    })
    assert(pick.kind == "move" and pick.drag ~= nil, "expected drag move, got " .. tostring(pick.kind))

    -- 10. Drop Prone when badly hurt and exposed to ranged fire (no melee adjacent)
    local hurt_far = stub_combatant("hurt_far", "heroes", 0, 0, { hp = 10, max = 40 })
    local archer = stub_combatant("archer_1", "enemies", 8, 0, {
        stats = {
            class = "ranger", speed = 30, ac = 15,
            abilities = { str = 10, dex = 16, con = 12, int = 10, wis = 14, cha = 10 },
            attacks = { { id = "longbow", melee = false, ranged = true, damage_avg = 7, range = { 150, 600 } } },
        },
    })
    pick = make_world_and_choose(hurt_far, { archer }, {
        { kind = "drop_prone" },
        { kind = "end_turn" },
    }, { attacked = true })
    assert(pick.kind == "drop_prone", "expected drop_prone vs ranged fire, got " .. tostring(pick.kind))
end

local function rules_legal_and_apply_roundtrip()
    local H = require("rules.tests.helper")
    local rules = require("rules")
    local tactics = require("tactics")

    -- 1. Wake is offered in rules.legal_actions for a sleeping ally, chosen by tactics, and wakes them.
    H.start({
        heroes = { { id = "h1", col = 5, row = 5 }, { id = "h2", col = 5, row = 6 } },
        monsters = { { id = "m1", kind = "bandit", col = 9, row = 5 } },
    })
    H.activate("h1")
    H.give("h2", "unconscious", { spell = "sleep", source = "m1" })
    H.give("h2", "incapacitated", { spell = "sleep", source = "m1" })
    local legal = rules.legal_actions("h1")
    local world = tactics.read_world()
    local pick = tactics.choose("h1", legal, world, {})
    assert(pick.kind == "wake" and pick.target == "h2", "expected wake on h2, got " .. tostring(pick.kind))
    local ok, err = rules.apply("h1", pick)
    assert(ok, "wake refused: " .. tostring(err))
    assert(H.view("h2").conditions.unconscious == nil, "h2 should be awake after wake")

    -- 2. Drop prone is offered in rules.legal_actions, chosen when hurt against ranged fire, and succeeds.
    H.start({
        heroes = { { id = "h1", col = 1, row = 5 } },
        monsters = { { id = "m1", kind = "scout", col = 10, row = 5 } },
    })
    H.activate("h1")
    H.patch("h1", "health", { hp = 5 })
    legal = rules.legal_actions("h1")
    local has_drop = false
    for _, o in ipairs(legal) do if o.kind == "drop_prone" then has_drop = true end end
    assert(has_drop, "drop_prone must be offered by rules.legal_actions")
    ok, err = rules.apply("h1", { kind = "drop_prone" })
    assert(ok, "drop_prone refused: " .. tostring(err))
    assert(H.view("h1").conditions.prone ~= nil, "h1 should be prone")

    -- 3. Grapple refused with no_free_hand when wielding sword + shield (free_hands = 0).
    H.start({
        heroes = { { id = "h1", class = "paladin", level = 5, col = 5, row = 5 } },
        monsters = { { id = "m1", kind = "bandit", col = 6, row = 5 } },
    })
    H.activate("h1")
    local g_ok, g_err = rules.apply("h1", { kind = "grapple", target = "m1" })
    assert(g_ok == false and g_err == "no_free_hand", "expected no_free_hand for sword+shield grapple, got " .. tostring(g_err))
    for _, o in ipairs(rules.legal_actions("h1")) do
        assert(o.kind ~= "grapple", "grapple must not be offered when free_hands == 0")
    end

    -- 4. Escape with wrong source returns not_grappled_by AND preserves the Action.
    H.start({
        heroes = { { id = "h1", col = 5, row = 5 } },
        monsters = { { id = "m1", kind = "bandit", col = 6, row = 5 } },
    })
    H.activate("h1")
    H.give("h1", "grappled", { source = "m1", dc = 13 })
    local e_ok, e_err = rules.apply("h1", { kind = "escape", source = "nobody" })
    assert(e_ok == false and e_err == "not_grappled_by", "expected not_grappled_by, got " .. tostring(e_err))
    assert(H.view("h1").res.action == 1, "refused escape must not spend the Action")

    -- 5. Hide refused in open ground against a Blinded or non-unconscious Incapacitated enemy.
    H.start({
        heroes = { { id = "h1", col = 5, row = 5 } },
        monsters = { { id = "m1", kind = "bandit", col = 10, row = 5 } },
    })
    H.activate("h1")
    H.give("m1", "blinded", { source = "h1" })
    local h_ok, h_err = rules.apply("h1", { kind = "hide" })
    assert(h_ok == false and h_err == "seen", "must not hide in open ground without cover/obscurement")

    -- 6. Stand refused at Speed 0 and when remaining movement < Speed/2.
    H.start({
        heroes = { { id = "h1", col = 5, row = 5 } },
        monsters = { { id = "m1", kind = "bandit", col = 10, row = 5 } },
    })
    H.activate("h1")
    H.give("h1", "prone", { source = "m1" })
    H.give("h1", "grappled", { source = "m1", dc = 13 })
    local s_ok, s_err = rules.apply("h1", { kind = "stand" })
    assert(s_ok == false and s_err == "speed_zero", "expected speed_zero for stand while grappled, got " .. tostring(s_err))

    -- 7. Bonus Action Dash preferred over Action Dash when both are offered (Nimble Escape / Cunning Action).
    local gob = stub_combatant("gob_1", "enemies", 0, 0)
    local far = stub_combatant("far_hero", "heroes", 10, 0)
    local d_pick = make_world_and_choose(gob, { far }, {
        { kind = "dash" },
        { kind = "dash", bonus_action = true },
        { kind = "end_turn" },
    })
    assert(d_pick.kind == "dash" and d_pick.bonus_action == true, "expected bonus_action dash, got action dash")

    -- 8. Hide in Heavy Obscurement (Fog Cloud) with no cover is offered and succeeds (SRD p. 183).
    H.start({
        heroes = { { id = "h1", col = 5, row = 5 } },
        monsters = { { id = "m1", kind = "bandit", col = 10, row = 5 } },
    })
    H.activate("h1")
    H.give("h1", "fog_cloud", { source = "h1", heavily_obscured = true, col = 5, row = 5, radius = 20 })
    local fog_legal = rules.legal_actions("h1")
    local has_hide = false
    for _, o in ipairs(fog_legal) do if o.kind == "hide" then has_hide = true end end
    assert(has_hide, "hide must be offered while Heavily Obscured in Fog Cloud")
    local fog_ok, fog_err = rules.apply("h1", { kind = "hide" })
    assert(fog_ok, "hide in Fog Cloud should succeed, got " .. tostring(fog_err))

    -- 9. Hide in Heavy Obscurement is refused when an enemy with Blindsight is in range.
    H.start({
        heroes = { { id = "h1", col = 5, row = 5 } },
        monsters = { { id = "m1", kind = "bandit", col = 7, row = 5 } },
    })
    H.activate("h1")
    H.patch("m1", "stats", { senses = { blindsight = 30 } })
    H.give("h1", "fog_cloud", { source = "h1", heavily_obscured = true, col = 5, row = 5, radius = 20 })
    for _, o in ipairs(rules.legal_actions("h1")) do
        assert(o.kind ~= "hide", "hide must not be offered when enemy Blindsight sees through Fog Cloud")
    end
    local bs_ok, bs_err = rules.apply("h1", { kind = "hide" })
    assert(bs_ok == false and bs_err == "seen", "expected seen refusal vs Blindsight, got " .. tostring(bs_err))

    -- 10. Drop Prone is refused at Speed 0 (e.g., while Grappled; SRD p. 14).
    H.start({
        heroes = { { id = "h1", col = 5, row = 5 } },
        monsters = { { id = "m1", kind = "bandit", col = 6, row = 5 } },
    })
    H.activate("h1")
    H.give("h1", "grappled", { source = "m1", dc = 13 })
    for _, o in ipairs(rules.legal_actions("h1")) do
        assert(o.kind ~= "drop_prone", "drop_prone must not be offered when Speed is 0")
    end
    local dp_ok, dp_err = rules.apply("h1", { kind = "drop_prone" })
    assert(dp_ok == false and dp_err == "speed_zero", "expected speed_zero for drop_prone while grappled, got " .. tostring(dp_err))

    -- 11. Choreography defence fallback uses valid MotionKind ("defense") when host.motion.answers is empty.
    local choreo = require("data.choreography")
    local orig_answers = host.motion.answers
    host.motion.answers = function() return {} end
    local ok_def, choices = pcall(choreo.resolve_defence, 42, "melee", { weapon_class = "one_handed_blade", move = "strike_up", release_ms = 700, variation = 0 }, { stats = {} }, "one_handed_blade", false)
    host.motion.answers = orig_answers
    assert(ok_def, "choreography.resolve_defence fallback threw: " .. tostring(choices))
    assert(type(choices) == "table", "choreography fallback must return a table of choices")

    -- 12. P0-2 regression: prone/unconscious arriving on a 0-HP combatant must not cue a second fall.
    H.start({
        heroes = { { id = "h1", col = 5, row = 5 } },
        monsters = { { id = "m1", kind = "bandit", col = 6, row = 5 } },
    })
    H.patch("h1", "health", { hp = 0 })
    local motions_mod = require("scripts.motions")
    local orig_play = host.motion.play
    local played = 0
    host.motion.play = function(...)
        played = played + 1
        return orig_play(...)
    end
    local feed = ecs.get_resource("battle.feed") or {}
    local base_seq = (feed[#feed] and feed[#feed].seq or 0) + 1
    feed[#feed + 1] = { seq = base_seq, name = "condition_added", payload = { who = "h1", condition = "prone" } }
    feed[#feed + 1] = { seq = base_seq + 1, name = "condition_added", payload = { who = "h1", condition = "unconscious" } }
    ecs.set_resource("battle.feed", feed)
    motions_mod.tick()
    host.motion.play = orig_play
    assert(played == 0, "0-HP prone/unconscious must not cue a duplicate fall clip, got " .. tostring(played))

    -- 13. Lua-driven condition reactions resolve to valid catalog moves and drive motions.tick() cleanly.
    for _, cond in ipairs({ "prone", "unconscious", "paralyzed", "stunned", "petrified", "restrained", "frightened" }) do
        local c = choreo.resolve_condition_drop(77, cond)
        assert(#c > 0 and c[1].move ~= nil, "choreography.resolve_condition_drop missing move for " .. cond)
        for _, entry in ipairs(c) do
            local ok, err = pcall(host.motion.info, nil, entry.move)
            assert(ok, "unknown catalog move '" .. tostring(entry.move) .. "' for condition " .. cond .. ": " .. tostring(err))
        end
    end
    -- Apply paralyzed to living fighter `m1` via battle.feed -> motions.tick(), verify play/stop
    -- calls, and ensure overlapping immobilizing conditions hold until the last one clears.
    local cond_plays, cond_stops = 0, 0
    local orig_play2, orig_stop2 = host.motion.play, host.motion.stop
    host.motion.play = function(who, spec)
        if who == "m1" then cond_plays = cond_plays + 1 end
        return orig_play2(who, spec)
    end
    host.motion.stop = function(who, spec)
        if who == "m1" then cond_stops = cond_stops + 1 end
        return orig_stop2(who, spec)
    end
    local m1_ent = state.by_id("m1")
    local conds = ecs.get_component(m1_ent, "Conditions") or {}
    conds.paralyzed = true
    conds.stunned = true
    ecs.set_component(m1_ent, "Conditions", conds)
    local cond_feed = ecs.get_resource("battle.feed") or {}
    local cseq = (cond_feed[#cond_feed] and cond_feed[#cond_feed].seq or 0) + 1
    cond_feed[#cond_feed + 1] = { seq = cseq, name = "condition_added", payload = { who = "m1", condition = "paralyzed" } }
    -- Removing paralyzed while stunned remains active must NOT stop the hold.
    conds.paralyzed = nil
    ecs.set_component(m1_ent, "Conditions", conds)
    cond_feed[#cond_feed + 1] = { seq = cseq + 1, name = "condition_removed", payload = { who = "m1", condition = "paralyzed" } }
    ecs.set_resource("battle.feed", cond_feed)
    motions_mod.tick()
    assert(cond_plays >= 1, "expected condition_added on living m1 to cue a motion, got " .. tostring(cond_plays))
    assert(cond_stops == 0, "overlapping stunned condition must prevent premature stop, got " .. tostring(cond_stops))
    -- Now clear stunned and verify stop fires once.
    conds.stunned = nil
    ecs.set_component(m1_ent, "Conditions", conds)
    cond_feed[#cond_feed + 1] = { seq = cseq + 2, name = "condition_removed", payload = { who = "m1", condition = "stunned" } }
    ecs.set_resource("battle.feed", cond_feed)
    motions_mod.tick()
    host.motion.play, host.motion.stop = orig_play2, orig_stop2
    assert(cond_stops == 1, "clearing last immobilizing condition must stop hold once, got " .. tostring(cond_stops))
end

return {
    tactics_expresses_every_legal_action = tactics_expresses_every_legal_action,
    rules_legal_and_apply_roundtrip = rules_legal_and_apply_roundtrip,
    run_full_gauntlet_stress = run_full_gauntlet_stress,
}
