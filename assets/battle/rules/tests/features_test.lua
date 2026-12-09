-- The feature hook dispatcher (rules/features/init.lua, rules/features/HOOKS.md): every hook with
-- a feature defined only for these tests, the worked Evasion example, limited uses, offers,
-- reactions and auras.
local H = require("rules.tests.helper")
local rules = require("rules")
local features = require("rules.features")
local attack = require("rules.attack")
local saves = require("rules.saves")
local damage = require("rules.damage")
local movement = require("rules.movement")
local stats = require("rules.stats")
local state = require("rules.state")
local conditions = require("rules.conditions")

-- The worked example of HOOKS.md, under a test id.
features.define("example_evasion", {
    name = "Evasion", page = 63,
    save_result = function(ctx, me)
        if ctx.saver.id ~= me.id or ctx.ability ~= "dex" or not ctx.half then return end
        if conditions.incapacitated(me) then return end
        ctx.damage_multiplier = ctx.success and 0 or 0.5
    end,
})

features.define("test_aim", {
    attack_roll = function(ctx, me, params)
        if ctx.attacker.id ~= me.id then return end
        ctx.bonus = ctx.bonus + params.bonus
        ctx.crit_range = 18
        ctx.notes[#ctx.notes + 1] = "test_aim"
    end,
})

features.define("test_blur", {
    attack_roll = function(ctx, me)
        if ctx.target.id == me.id then ctx.disadvantage[#ctx.disadvantage + 1] = "test_blur" end
    end,
})

features.define("test_sure", {
    attack_hit = function(ctx, me)
        if ctx.attacker.id ~= me.id then return end
        ctx.hit = true
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { 1, 4 }, bonus = 0, type = "fire" }
    end,
})

features.define("test_max", {
    damage_roll = function(ctx, me)
        if ctx.attacker.id ~= me.id then return end
        for index, part in ipairs(ctx.rolled) do
            ctx.rolled[index] = { type = part.type, sides = part.sides, faces = part.faces, bonus = part.bonus,
                total = part.sides * #part.faces + part.bonus }
        end
    end,
})

features.define("test_hide", {
    damage_taken = function(ctx, me)
        if ctx.target.id ~= me.id then return end
        ctx.resist[#ctx.resist + 1] = "slashing"
        for _, part in ipairs(ctx.parts) do part.total = math.max(0, part.total - 2) end
        ctx.notes[#ctx.notes + 1] = "test_hide"
    end,
})

features.define("test_luck", {
    save_roll = function(ctx, me)
        if ctx.saver.id ~= me.id then return end
        ctx.bonus = ctx.bonus + 3
        ctx.advantage[#ctx.advantage + 1] = "test_luck"
    end,
})

features.define("test_stubborn", {
    save_result = function(ctx, me)
        if ctx.saver.id ~= me.id or ctx.success then return end
        ctx.success = true
        ctx.changed_by = "test_stubborn"
    end,
})

features.define("test_alert", {
    check_roll = function(ctx, me)
        if ctx.checker.id == me.id and ctx.initiative then ctx.bonus = ctx.bonus + 5 end
    end,
})

features.define("test_tough", {
    reduced_to_zero = function(ctx, me)
        if ctx.target.id ~= me.id then return end
        ctx.hp_after = 1
        ctx.kept_up_by = "test_tough"
    end,
})

local log = {}
features.define("test_clock", {
    turn_start = function(me) log[#log + 1] = "turn_start:" .. me.id end,
    turn_end = function(me) log[#log + 1] = "turn_end:" .. me.id end,
    round_start = function(me) log[#log + 1] = "round_start:" .. me.id end,
})

features.define("test_rally", {
    uses = function(_, params) return { max = params.uses, recharge = "short" } end,
    offers = function(me, list)
        if features.left(me, "test_rally") > 0 and (me.res.bonus_action or 0) > 0 then
            list[#list + 1] = { kind = "feature", feature = "test_rally", bonus_action = true, uses = 1 }
        end
    end,
    apply = function(me, _, _, rules_ctx)
        if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if features.left(me, "test_rally") <= 0 then return false, "no_uses" end
        me.res.bonus_action = me.res.bonus_action - 1
        features.spend(me, "test_rally")
        me.health.temp = 5
        state.put(me, "health")
        state.emit(rules_ctx, "test_rally", { who = me.id, temp = 5 })
        return true
    end,
})

features.define("test_breath", {
    uses = function() return { max = 1, recharge = "recharge_5_6" } end,
})

features.define("test_reflex", {
    uses = function() return { max = 1, recharge = "turn" } end,
})

features.define("test_quick", {
    speed = function(_, ctx) ctx.speed = ctx.speed + 10 end,
})

features.define("test_tripwire", {
    reaction_offers = function(event, list, me)
        if event.kind ~= "leaving_square" or event.mover.info.side == me.info.side then return end
        if (me.res.reaction or 0) <= 0 then return end
        list[#list + 1] = { reactor = me.id, kind = "feature", feature = "test_tripwire", target = event.mover.id }
    end,
    apply = function(me, action, _, rules_ctx)
        if not action.offer then return false, "not_a_reaction" end
        me.res.reaction = 0
        state.put(me, "res")
        state.emit(rules_ctx, "test_tripwire", { who = me.id, target = action.offer.target })
        return true
    end,
})

features.define("test_banner", {
    aura = function(me)
        if conditions.incapacitated(me) then return nil end
        return { range = 10, affects = "allies",
            save_roll = function(ctx, _, _, _, subject)
                if ctx.saver.id == subject.id then ctx.bonus = ctx.bonus + 2 end
            end }
    end,
})

local function start(heroes, monsters)
    H.start({ heroes = heroes, monsters = monsters })
    H.activate(heroes[1].id)
end

local function swing(attacker, target)
    local view = H.view(attacker)
    return attack.weapon_attack(H.ctx(), view, H.view(target), stats.attack(view.stats, "greatsword"),
        { mode = "melee", savage = false })
end

H.test("define refuses an unknown field, a hook that is not a function and a repeated id", function()
    t.eq((pcall(features.define, "test_bad", { nonsense = function() end })), false)
    t.eq((pcall(features.define, "test_bad", { attack_roll = 3 })), false)
    t.eq((pcall(features.define, "test_aim", {})), false)
    t.eq(features.get("test_bad"), nil)
end)

H.test("has returns the parameters; a combatant without the feature gets nil", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    H.feature("hero", "test_aim", { bonus = 4 })
    t.eq(features.has(H.view("hero"), "test_aim"), { bonus = 4 })
    t.eq(features.has(H.view("foe"), "test_aim"), nil)
end)

H.test("Evasion example: a successful Dexterity save against Fireball takes no damage", function()
    start({ { id = "wizard", class = "wizard", level = 5, col = 1, row = 1 }, { id = "rogue", col = 10, row = 1 } },
        { { id = "foe", kind = "ogre", col = 15, row = 15 } })
    H.feature("rogue", "example_evasion")
    H.rig({ { 6, 6, 6, 6, 6, 6, 6, 6 }, { 20 } })
    local ok, events = rules.apply("wizard", { kind = "cast", spell = "fireball", point = { col = 10, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "saving_throw")[1].damage_multiplier, 0)
    t.eq(H.view("rogue").health.hp, H.view("rogue").health.max)
end)

H.test("Evasion example: half on a failed save; nothing changes while Incapacitated", function()
    start({ { id = "wizard", class = "wizard", level = 5, col = 1, row = 1 }, { id = "rogue", col = 10, row = 1 } },
        { { id = "foe", kind = "ogre", col = 15, row = 15 } })
    H.feature("rogue", "example_evasion")
    H.rig({ { 6, 6, 6, 6, 6, 6, 6, 6 }, { 2 } })
    rules.apply("wizard", { kind = "cast", spell = "fireball", point = { col = 10, row = 1 } })
    local rogue = H.view("rogue")
    t.eq(rogue.health.max - rogue.health.hp, 24)
    H.patch("rogue", "health", { hp = rogue.health.max })
    H.give("rogue", "incapacitated", { source = "foe" })
    H.patch("wizard", "res", { action = 1 })
    H.rig({ { 6, 6, 6, 6, 6, 6, 6, 6 }, { 20 } })
    local turn = state.turn()
    turn.round = turn.round + 1
    state.set_turn(turn)
    H.activate("wizard")
    rules.apply("wizard", { kind = "cast", spell = "fireball", point = { col = 10, row = 1 } })
    rogue = H.view("rogue")
    t.eq(rogue.health.max - rogue.health.hp, 24, "a success only halves")
end)

H.test("attack_roll: the attacker's bonus, crit range and notes reach the roll and its event", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    H.feature("hero", "test_aim", { bonus = 4 })
    H.rig({ { 18 }, { 1, 1, 1, 1 } })
    local result = swing("hero", "foe")
    t.eq(result.bonus_features, 4)
    t.eq(result.total, 18 + result.bonus + 4)
    t.eq(result.crit_range, 18)
    t.eq(result.critical, true)
    t.eq(result.notes, { "test_aim" })
end)

H.test("attack_roll: the target's feature gives the attacker Disadvantage", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    H.feature("foe", "test_blur")
    H.rig({ { 15, 3 } })
    local result = swing("hero", "foe")
    t.eq(result.disadvantage, { "test_blur" })
    t.eq(result.kept, 3)
end)

-- A status that carries hooks (Faerie Fire's shape): attacks against its bearer have Advantage; at
-- the start of its bearer's turn it notes the source.
local status_seen = {}
features.define("test_lit", {
    status = true,
    attack_roll = function(ctx, owner, entry)
        if ctx.target.id == owner.id then ctx.advantage[#ctx.advantage + 1] = "test_lit" end
        status_seen[#status_seen + 1] = entry.instances[1].source
    end,
    turn_start = function(owner, entry) status_seen[#status_seen + 1] = owner.id .. ":" .. entry.instances[1].source end,
})

features.define("test_unflagged", {
    attack_roll = function(ctx) ctx.advantage[#ctx.advantage + 1] = "test_unflagged" end,
})

H.test("a status with a definition (status = true) runs its hooks for the creature that bears it", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    H.give("foe", "test_lit", { source = "hero" })
    H.rig({ { 3, 15 }, { 1, 1 } })
    local result = swing("hero", "foe")
    t.eq(result.advantage, { "test_lit" })
    t.eq(result.kept, 15)
    t.eq(status_seen, { "hero" })
    H.activate("foe")
    t.eq(status_seen, { "hero", "foe:hero" })
    H.drop("foe", "test_lit")
    H.rig({ { 4 } })
    t.eq(swing("hero", "foe").advantage, {}, "gone with the status")
    H.give("foe", "test_unflagged", { source = "hero" })
    H.rig({ { 4 } })
    t.eq(swing("hero", "foe").advantage, {}, "a definition without status = true is a feature only")
end)

H.test("attack_hit: a miss made a hit, with extra damage dice", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    H.feature("hero", "test_sure")
    H.rig({ { 2 }, { 3, 3 }, { 2 } })
    local result = swing("hero", "foe")
    t.eq(result.hit, true)
    t.eq(result.extra_damage, { { dice = { 1, 4 }, bonus = 0, type = "fire" } })
    t.eq(H.view("foe").health.hp, 68 - (3 + 3 + 3) - 2)
    t.eq(H.left(), 0)
end)

H.test("damage_roll: a feature replaces the rolled parts", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    H.feature("hero", "test_max")
    H.rig({ { 15 }, { 1, 1 } })
    swing("hero", "foe")
    t.eq(H.view("foe").health.hp, 68 - (12 + 3))
end)

H.test("damage_taken: extra resisted types, changed parts and notes", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    H.feature("foe", "test_hide")
    local event = damage.apply(H.ctx(), H.view("foe"), { { type = "slashing", total = 12 },
        { type = "fire", total = 6 } }, {})
    t.eq(event.total, (12 - 2) // 2 + (6 - 2))
    t.eq(event.notes, { "test_hide" })
end)

H.test("save_roll: Advantage and a bonus before the d20", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 9, row = 5 } })
    H.feature("hero", "test_luck")
    H.rig({ { 5, 9 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "str", 15)
    t.eq(result.advantage, { "test_luck" })
    t.eq(result.bonus, H.view("hero").stats.saves.str + 3)
    t.eq(result.total, 9 + result.bonus)
end)

H.test("save_result: a failure turned into a success names the feature; half on a halving success", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 9, row = 5 } })
    H.feature("hero", "test_stubborn")
    H.rig({ { 2 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "con", 20, { half = true })
    t.eq(result.success, true)
    t.eq(result.changed_by, "test_stubborn")
    t.eq(result.damage_multiplier, 1, "the share was set before the hook; the hook did not change it")
    H.rig({ { 20 } })
    t.eq(saves.roll(H.ctx(), H.view("foe"), "dex", 10, { half = true }).damage_multiplier, 0.5)
end)

H.test("check_roll: an Initiative-only bonus does not touch other checks", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 9, row = 5 } })
    H.feature("hero", "test_alert")
    local hero = H.view("hero")
    H.rig({ { 10 } })
    t.eq(saves.check(H.ctx(), hero, "dex", nil, nil).bonus, stats.check_bonus(hero.stats, "dex", nil))
    H.constant(10)
    local ctx = H.ctx()
    require("rules.initiative").roll(ctx, { H.view("hero"), H.view("foe") }, {})
    local rolled = H.named(ctx.events, "initiative")
    local mine = rolled[1].who == "hero" and rolled[1] or rolled[2]
    t.eq(mine.bonus, hero.stats.initiative + 5)
end)

H.test("reduced_to_zero: the feature keeps the creature at 1 HP", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    H.feature("foe", "test_tough")
    local event = damage.apply(H.ctx(), H.view("foe"), { { type = "fire", total = 100 } }, {})
    t.eq(event.result, "kept_up")
    t.eq(event.kept_up_by, "test_tough")
    t.eq(H.view("foe").health.hp, 1)
end)

H.test("turn_start, turn_end and round_start run for the owner", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 15, row = 15 } })
    H.feature("hero", "test_clock")
    for index in pairs(log) do log[index] = nil end
    H.activate("hero")
    t.eq(log, { "turn_start:hero" })
    require("rules.turn").round_start(H.ctx())
    t.eq(log[2], "round_start:hero")
    H.constant(10)
    rules.apply("hero", { kind = "end_turn" })
    t.eq(log[3], "turn_end:hero")
end)

H.test("offers and apply: a feature action is offered, spends its use and is refused after", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 15, row = 15 } })
    H.feature("hero", "test_rally", { uses = 1 })
    t.eq(H.view("hero").res.uses.test_rally, { left = 1, max = 1, recharge = "short" })
    local offer = H.find(rules.legal_actions("hero"), { kind = "feature", feature = "test_rally" })
    t.ok(offer ~= nil, "offered")
    local ok, events = rules.apply("hero", offer)
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "test_rally")[1].temp, 5)
    t.eq(H.view("hero").health.temp, 5)
    t.eq(features.left(H.view("hero"), "test_rally"), 0)
    t.eq(H.find(rules.legal_actions("hero"), { kind = "feature", feature = "test_rally" }), nil)
    H.patch("hero", "res", { bonus_action = 1 })
    local _, reason = rules.apply("hero", offer)
    t.eq(reason, "no_uses")
    H.activate("foe")
    _, reason = rules.apply("foe", { kind = "feature", feature = "test_rally" })
    t.eq(reason, "unknown_feature")
end)

H.test("uses: 'turn' refills at the owner's turn; 'recharge_5_6' on a 5 or 6", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 15, row = 15 } })
    H.feature("hero", "test_reflex")
    t.ok(features.spend(H.view("hero"), "test_reflex"))
    t.eq(features.spend(H.view("hero"), "test_reflex"), false)
    H.activate("hero")
    t.eq(features.left(H.view("hero"), "test_reflex"), 1)
    H.feature("foe", "test_breath")
    features.spend(H.view("foe"), "test_breath")
    H.rig({ { 4 } })
    H.activate("foe")
    t.eq(features.left(H.view("foe"), "test_breath"), 0)
    H.rig({ { 5 } })
    local ctx = H.ctx()
    features.recharge(ctx, H.view("foe"))
    t.eq(features.left(H.view("foe"), "test_breath"), 1)
    t.eq(H.named(ctx.events, "recharge")[1], { kind = "recharge", who = "foe", use = "test_breath", faces = { 5 },
        recharged = true, text = "{who} rolls 5 and recharges Test Breath" })
end)

H.test("speed: a feature adds to Speed; Grappled still makes it 0", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 15, row = 15 } })
    H.feature("hero", "test_quick")
    t.eq(movement.speed(H.view("hero")), 40)
    H.give("hero", "grappled", { source = "foe" })
    t.eq(movement.speed(H.view("hero")), 0)
end)

H.test("reaction_offers: a feature reaction pauses the move and is answered through apply", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "warden", kind = "bandit", col = 9, row = 5 } })
    H.feature("warden", "test_tripwire")
    local ok = rules.apply("hero", { kind = "move", path = { { col = 4, row = 5 }, { col = 3, row = 5 } } })
    t.ok(ok)
    t.eq(rules.pending(), { mover = "hero", reactor = "warden", kind = "feature" })
    local choice = H.find(rules.legal_actions("warden"), { kind = "feature", feature = "test_tripwire" })
    t.eq(choice, { kind = "feature", feature = "test_tripwire", target = "hero", reaction = true })
    local answered, events = rules.apply("warden", choice)
    t.ok(answered, tostring(events))
    t.eq(H.named(events, "test_tripwire")[1].target, "hero")
    t.eq(H.view("warden").res.reaction, 0)
    t.eq(H.view("hero").pos, { col = 3, row = 5 }, "the move goes on; no second offer without a Reaction")
end)

H.test("aura: allies within range get its bonus; not farther, not enemies, not while Incapacitated", function()
    start({ { id = "hero", col = 5, row = 5 }, { id = "near", col = 7, row = 5 }, { id = "far", col = 8, row = 5 } },
        { { id = "foe", kind = "bandit", col = 6, row = 5 } })
    H.feature("hero", "test_banner")
    local function bonus(id)
        H.rig({ { 10 } })
        return saves.roll(H.ctx(), H.view(id), "wis", 10).bonus - H.view(id).stats.saves.wis
    end
    t.eq(bonus("hero"), 2)
    t.eq(bonus("near"), 2)
    t.eq(bonus("far"), 0)
    t.eq(bonus("foe"), 0)
    H.give("hero", "incapacitated", { source = "foe" })
    t.eq(bonus("near"), 0)
end)

local seen_hit = {}
features.define("test_watch", {
    attack_hit = function(ctx, me)
        if ctx.attacker.id ~= me.id then return end
        seen_hit.roll_mode, seen_hit.advantage = ctx.roll_mode, ctx.advantage
        seen_hit.choice = ctx.options and ctx.options.action and ctx.options.action.test_choice
        local target = ctx.target
        ctx.after_damage[#ctx.after_damage + 1] = function()
            seen_hit.hp_then = state.get(state.new_ctx(), target.id).health.hp
        end
    end,
    damage_taken = function(ctx, me)
        if ctx.source and ctx.source.id == me.id then seen_hit.attack_roll = ctx.attack_roll end
    end,
})

features.define("test_reliable", {
    check_roll = function(ctx, me)
        if ctx.checker.id == me.id and ctx.proficient then ctx.min_d20 = 10 end
    end,
})

features.define("test_cunning", {
    build = function(stats) stats.bonus_actions.test_cunning = { options = { "dash", "disengage", "hide" } } end,
})

H.test("attack_hit sees the roll mode, the action's own fields; after_damage runs once the damage is dealt", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    H.feature("hero", "test_watch")
    H.give("foe", "prone", { source = "hero" })
    for key in pairs(seen_hit) do seen_hit[key] = nil end
    H.rig({ { 4, 15 }, { 3, 3 } })
    local ok = rules.apply("hero", { kind = "attack", weapon = "greatsword", target = "foe", test_choice = "trip",
        savage = false })
    t.ok(ok)
    t.eq(seen_hit.roll_mode, "advantage")
    t.eq(seen_hit.advantage, { "prone_target" })
    t.eq(seen_hit.choice, "trip")
    t.eq(seen_hit.attack_roll, true)
    t.eq(seen_hit.hp_then, 68 - (3 + 3 + 3), "after the damage")
end)

H.test("check_roll: proficient comes from the skill proficiencies; min_d20 lifts a low d20", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 15, row = 15 } })
    H.feature("hero", "test_reliable")
    local hero = H.view("hero")
    t.eq(hero.stats.skill_proficiencies, { "athletics", "intimidation", "perception", "survival" })
    local skill = "perception"
    local ability = stats.SKILL_ABILITY[skill]
    H.rig({ { 3 } })
    local result = saves.check(H.ctx(), hero, ability, skill, 15)
    t.eq(result.proficient, true)
    t.eq(result.faces, { 3 })
    t.eq(result.kept, 10)
    t.eq(result.min_d20, 10)
    t.eq(result.total, 10 + result.bonus)
    H.rig({ { 3 } })
    result = saves.check(H.ctx(), hero, "cha", nil, 15)
    t.eq(result.proficient, false)
    t.eq(result.kept, 3)
end)

H.test("a Stats.bonus_actions entry opens Dash, Disengage and Hide as Bonus Actions", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 15, row = 15 } })
    local _, reason = rules.apply("hero", { kind = "dash", bonus_action = true })
    t.eq(reason, "no_bonus_dash")
    H.feature("hero", "test_cunning")
    local list = rules.legal_actions("hero")
    t.ok(H.find(list, { kind = "dash", bonus_action = true }) ~= nil, "Dash offered")
    t.ok(H.find(list, { kind = "disengage", bonus_action = true }) ~= nil, "Disengage offered")
    local ok, events = rules.apply("hero", { kind = "dash", bonus_action = true })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "dash")[1].cost, "bonus_action")
    t.eq(H.view("hero").res.bonus_action, 0)
    t.eq(H.view("hero").res.action, 1)
end)

H.test("a use that is not a record is an error naming the combatant, not zero uses", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 15, row = 15 } })
    H.patch("hero", "res", { uses = { test_rally = 0 } })
    local ok, err = pcall(features.left, H.view("hero"), "test_rally")
    t.eq(ok, false)
    t.ok(tostring(err):find("Resources.uses.test_rally of hero must be a record", 1, true) ~= nil, tostring(err))
end)

H.test("a live reload of a feature file defines its features again without error", function()
    features.load()
    t.ok(features.get("second_wind") ~= nil, "loaded")
    package.loaded["rules.features.fighter"] = nil
    t.ok(pcall(require, "rules.features.fighter"), "the fighter file loads a second time")
    t.ok(features.get("second_wind") ~= nil, "still defined")
end)

H.test("the same id from two files is an error naming both", function()
    local chunk = load('require("rules.features").define("test_aim", {})', "@rules/features/elsewhere.lua", "t")
    local ok, err = pcall(chunk)
    t.eq(ok, false)
    t.ok(tostring(err):find("defined twice", 1, true) ~= nil, tostring(err))
    t.ok(tostring(err):find("elsewhere.lua", 1, true) ~= nil, tostring(err))
end)

features.define("test_trait", {
    uses = function() return { max = 3, recharge = "long" } end,
    build = function(stats) stats.trait_built = true end,
})

H.test("a monster's stat-block traits are its features: build runs and uses start full", function()
    local monsters = require("data.monsters")
    monsters.test_beast = require("rules.util").copy(monsters.bandit)
    monsters.test_beast.traits = { test_trait = true }
    local ok, err = pcall(function()
        start({ { id = "hero", col = 5, row = 5 } }, { { id = "beast", kind = "test_beast", col = 15, row = 15 } })
        t.eq(H.view("beast").stats.features.test_trait, true)
        t.eq(H.view("beast").stats.trait_built, true)
        t.eq(H.view("beast").res.uses.test_trait, { left = 3, max = 3, recharge = "long" })
    end)
    monsters.test_beast = nil
    if not ok then error(err, 0) end
end)

-- check_result (Stroke of Luck's shape: a failed check's d20 counts as a 20; a +3 after the roll).
features.define("test_lucky", {
    check_result = function(ctx, me)
        if ctx.checker.id ~= me.id or ctx.success ~= false then return end
        if ctx.ability == "str" then ctx.natural = 20 else ctx.total = ctx.total + 3 end
        ctx.notes[#ctx.notes + 1] = "test_lucky"
    end,
})

H.test("check_result: after the roll a feature changes the total or the d20; the success follows", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 9, row = 5 } })
    H.feature("hero", "test_lucky")
    local hero = H.view("hero")
    H.rig({ { 2 } })
    local result = saves.check(H.ctx(), hero, "str", nil, 25)
    t.eq({ result.kept, result.natural }, { 2, 20 })
    t.eq(result.total, 20 + stats.check_bonus(hero.stats, "str", nil))
    t.eq(result.success, result.total >= 25)
    t.eq(result.changed_by, { "test_lucky" })
    local base = stats.check_bonus(hero.stats, "cha", nil)
    H.rig({ { 10 } })
    result = saves.check(H.ctx(), hero, "cha", nil, 14 + base)
    t.eq({ result.total, result.success }, { 13 + base, false }, "+3 is not enough")
    H.rig({ { 12 } })
    result = saves.check(H.ctx(), hero, "cha", nil, 14 + base)
    t.eq({ result.total, result.success, result.changed_by }, { 15 + base, true, { "test_lucky" } })
    H.rig({ { 19 } })
    t.eq(saves.check(H.ctx(), hero, "cha", nil, 14 + base).changed_by, nil, "a success is left alone")
end)

-- save_result sees the natural d20 and the condition the save is against.
local seen_save = nil
features.define("test_save_seen", {
    save_result = function(ctx, me)
        if ctx.saver.id == me.id then seen_save = { natural = ctx.natural, against = ctx.against } end
    end,
})

H.test("save_result: the natural d20 and the condition the save is against", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 9, row = 5 } })
    H.feature("hero", "test_save_seen")
    H.rig({ { 1 } })
    saves.roll(H.ctx(), H.view("hero"), "wis", 10, { against = "frightened" })
    t.eq(seen_save, { natural = 1, against = "frightened" })
end)

-- death_save (Defy Death's shape, p. 49: Advantage, and 18-20 count as a 20).
features.define("test_defy", {
    death_save = function(ctx, me)
        if ctx.saver.id ~= me.id then return end
        ctx.advantage[#ctx.advantage + 1] = "test_defy"
        ctx.revive_min = 18
    end,
})

H.test("death_save: Advantage and a lower face that counts as a 20", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 9, row = 5 } })
    H.feature("hero", "test_defy")
    damage.apply(H.ctx(), H.view("hero"), { { type = "fire", total = H.view("hero").health.hp } }, {})
    H.rig({ { 4, 18 } })
    local ctx = H.ctx()
    require("rules.turn").begin(ctx, "hero")
    local save = H.named(ctx.events, "death_save")[1]
    t.eq({ save.mode, save.kept, save.result, save.revive_min }, { "advantage", 18, "revived", 18 })
    t.eq(H.view("hero").health.hp, 1)
end)

-- condition_immunity (Aura of Courage's shape) and a status that grants immunity (Mindless Rage).
features.define("test_brave", {
    condition_immunity = function(ctx, me)
        if ctx.target.id == me.id and ctx.condition == "frightened" then ctx.immune = true end
    end,
})

H.test("condition immunity from a feature hook or a status instance's condition_immunity", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    H.feature("hero", "test_brave")
    local ctx = H.ctx()
    t.eq(conditions.add(ctx, H.view("hero"), "frightened", { source = "foe" }), false)
    t.eq(H.named(ctx.events, "condition_immune")[1].condition, "frightened")
    t.ok(conditions.add(H.ctx(), H.view("hero"), "poisoned", { source = "foe" }) ~= false, "other conditions land")
    H.give("foe", "test_rage", { source = "foe", condition_immunity = { "charmed", "frightened" } })
    t.eq(conditions.add(H.ctx(), H.view("foe"), "charmed", { source = "hero" }), false)
    H.drop("foe", "test_rage")
    t.ok(conditions.add(H.ctx(), H.view("foe"), "charmed", { source = "hero" }) ~= false, "gone with the status")
end)

-- damage_taken's ignore_resistance (Overcome Defenses' shape).
features.define("test_overcome", {
    damage_taken = function(ctx, me)
        if ctx.source and ctx.source.id == me.id then ctx.ignore_resistance[#ctx.ignore_resistance + 1] = "bludgeoning" end
    end,
})

H.test("damage_taken: ignore_resistance makes the source's damage of a type ignore Resistance", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    H.patch("foe", "stats", { defenses = { resistances = { "bludgeoning", "fire" }, immunities = {}, vulnerabilities = {},
        condition_immunities = {} } })
    H.feature("hero", "test_overcome")
    local event = damage.apply(H.ctx(), H.view("foe"), { { type = "bludgeoning", total = 10 }, { type = "fire", total = 10 } },
        { source = "hero" })
    t.eq(event.total, 15)
    t.eq(damage.apply(H.ctx(), H.view("foe"), { { type = "bludgeoning", total = 10 } }, { source = "foe" }).total, 5,
        "only the feature owner's damage")
end)

-- action_done (Merge with Shadows' shape: a status ends after an action, Bonus Action or Reaction).
local done_seen = {}
features.define("test_after", {
    action_done = function(ctx, me)
        if ctx.actor.id == me.id then done_seen[#done_seen + 1] = { kind = ctx.action.kind, used = ctx.used } end
    end,
})

H.test("action_done: after an action resolves the actor's features learn what it spent", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 9, row = 5 } })
    H.feature("hero", "test_after")
    t.ok(rules.apply("hero", { kind = "dodge" }))
    t.ok(rules.apply("hero", { kind = "move", path = { { col = 4, row = 5 } } }))
    t.eq(done_seen, { { kind = "dodge", used = { "action" } }, { kind = "move", used = {} } })
end)

-- check_roll may change the ability (Primal Knowledge); attack_roll may forgo Advantage (Brutal Strike).
features.define("test_primal", {
    check_roll = function(ctx, me) if ctx.checker.id == me.id and ctx.skill == "stealth" then ctx.ability = "str" end end,
    attack_roll = function(ctx, me) if ctx.attacker.id == me.id then ctx.forgo_advantage = true end end,
})

H.test("check_roll may change the ability; attack_roll may forgo Advantage", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    H.feature("hero", "test_primal")
    local hero = H.view("hero")
    H.rig({ { 10 } })
    local result = saves.check(H.ctx(), hero, "dex", "stealth", 10)
    t.eq(result.ability, "str")
    t.eq(result.bonus, stats.check_bonus(hero.stats, "str", "stealth"))
    H.give("foe", "prone")
    H.rig({ { 1 } })
    local swing_result = swing("hero", "foe")
    t.eq(swing_result.advantage, {})
    t.eq(swing_result.roll_mode, "normal")
end)

-- A hook-carrying status offers and applies its own action and holds an aura (Flame Blade, Holy Aura).
local status_auras = {}
features.define("test_blade", {
    status = true,
    offers = function(view, list, entry)
        list[#list + 1] = { kind = "feature", feature = "test_blade", source = entry.instances[1].source }
    end,
    apply = function(view, action, entry)
        status_auras[#status_auras + 1] = "applied:" .. entry.instances[1].source
        return true
    end,
    aura = function(holder)
        return { range = 30, affects = "allies", save_roll = function(ctx, _, _, _, subject)
            if subject.id == ctx.saver.id then ctx.bonus = ctx.bonus + 1 end
        end }
    end,
})

H.test("a status carries offers, apply and an aura like a feature", function()
    start({ { id = "hero", col = 5, row = 5 }, { id = "ally", col = 6, row = 6 } }, { { id = "foe", kind = "ogre", col = 12, row = 5 } })
    H.give("hero", "test_blade", { source = "hero" })
    local option = H.find(rules.legal_actions("hero"), { kind = "feature", feature = "test_blade" })
    t.ok(option ~= nil, "offered")
    t.ok(rules.apply("hero", option))
    t.eq(status_auras, { "applied:hero" })
    H.rig({ { 10 } })
    t.eq(saves.roll(H.ctx(), H.view("ally"), "wis", 10).bonus, H.view("ally").stats.saves.wis + 1)
    H.drop("hero", "test_blade")
    t.eq(select(2, rules.apply("hero", { kind = "feature", feature = "test_blade" })), "unknown_feature")
end)

-- damage_dice (Martial Arts' shape): the weapon's die is replaced before the roll.
features.define("test_martial", {
    damage_dice = function(ctx, me)
        if ctx.attacker.id ~= me.id then return end
        ctx.parts[1].dice = { 1, 10 }
    end,
})

H.test("damage_dice: a feature changes a weapon's dice before they are rolled", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    H.feature("hero", "test_martial")
    H.patch("foe", "stats", { ac = 1 })
    H.rig({ { 15 }, { 7 } })
    local result = swing("hero", "foe")
    t.eq(result.damage.parts[1].dice, "1d10")
    t.eq(result.damage.parts[1].faces, { 7 })
end)

H.test("rests: short refills, short_one regains one, a long_rests wait holds a use for that many Long Rests", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 12, row = 5 } })
    local view = H.view("hero")
    view.res.uses = { a = { left = 0, max = 2, recharge = "short" }, b = { left = 0, max = 2, recharge = "short_one" },
        c = { left = 0, max = 1, recharge = "long", long_rests = 2 } }
    state.put(view, "res")
    features.rest(H.view("hero"), "short")
    t.eq({ features.left(H.view("hero"), "a"), features.left(H.view("hero"), "b"), features.left(H.view("hero"), "c") }, { 2, 1, 0 })
    features.rest(H.view("hero"), "long")
    t.eq({ features.left(H.view("hero"), "b"), features.left(H.view("hero"), "c") }, { 2, 0 }, "first of two Long Rests")
    features.rest(H.view("hero"), "long")
    t.eq(features.left(H.view("hero"), "c"), 0, "the wait is over")
    features.rest(H.view("hero"), "long")
    t.eq(features.left(H.view("hero"), "c"), 1)
end)

H.test("ends_on_source: the condition ends when its source is Incapacitated or dies (Turn Undead p. 37)", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 12, row = 5 } })
    conditions.add(H.ctx(), H.view("foe"), "frightened", { source = "hero", ends_on_source = { "incapacitated", "dead" } })
    conditions.add(H.ctx(), H.view("foe"), "poisoned", { source = "hero" })
    conditions.add(H.ctx(), H.view("hero"), "stunned", { source = "foe" })
    t.eq(H.view("foe").conditions.frightened, nil, "the source is Incapacitated")
    t.ok(H.view("foe").conditions.poisoned, "an instance without ends_on_source stays")
    conditions.add(H.ctx(), H.view("foe"), "frightened", { source = "hero", ends_on_source = { "dead" } })
    damage.die(H.ctx(), H.view("hero"), "test")
    t.eq(H.view("foe").conditions.frightened, nil, "the source died")
end)

features.define("test_reroll_save", {
    save_result = function(ctx, me)
        if ctx.saver.id ~= me.id or ctx.success then return end
        ctx.natural, ctx.total = 18, ctx.total + 17
    end,
})

H.test("save_result: a changed d20 and total reach the saving_throw event and decide the success", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 12, row = 5 } })
    H.feature("hero", "test_reroll_save")
    H.rig({ { 1 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "wis", 15, { reason = "test" })
    t.eq(result.kept, 18)
    t.eq(result.success, true)
    t.eq(result.rerolled_from.kept, 1)
    t.eq(result.damage_multiplier, 0)
end)

features.define("test_keep_focus", {
    concentration = function(ctx, me)
        if ctx.caster.id == me.id and ctx.spell == "hunters_mark" then ctx.keep = true end
    end,
})

H.test("concentration hook: a feature keeps Concentration with no save", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 12, row = 5 } })
    H.feature("hero", "test_keep_focus")
    H.give("hero", "concentrating", { source = "hero", spell = "hunters_mark", concentration = "hero" })
    local ctx = H.ctx()
    damage.apply(ctx, H.view("hero"), { { type = "bludgeoning", total = 30, faces = {} } }, { source = "foe" })
    t.ok(H.view("hero").conditions.concentrating)
    t.eq(#H.named(ctx.events, "concentration_kept"), 1)
    t.eq(#H.named(ctx.events, "saving_throw"), 0)
end)

features.define("test_swap", {
    initiative_order = function(ctx, me)
        local first = ctx.order[1]
        if first == me.id then return end
        for index, id in ipairs(ctx.order) do
            if id == me.id then ctx.order[1], ctx.order[index] = me.id, first end
        end
        ctx.notes[#ctx.notes + 1] = "test_swap"
    end,
})

H.test("initiative_order: a feature changes the order right after it is set", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 12, row = 5 } })
    H.feature("hero", "test_swap")
    H.patch("hero", "stats", { initiative = -5 })
    local ctx = H.ctx()
    H.constant(10)
    local order = require("rules.initiative").roll(ctx, state.all(ctx), {})
    t.eq(order[1], "hero")
    t.eq(H.named(ctx.events, "initiative_order")[1].notes, { "test_swap" })
end)

features.define("test_fate", {
    attack_hit = function(ctx, me)
        if ctx.attacker.id == me.id and not ctx.hit then ctx.total = ctx.total + 8 end
    end,
})

H.test("attack_hit: a changed total decides the hit", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    H.feature("hero", "test_fate")
    H.patch("foe", "stats", { ac = 20 })
    H.rig({ { 10 }, { 3, 3 } })
    local result = swing("hero", "foe")
    t.eq(result.total, 10 + stats.attack(H.view("hero").stats, "greatsword").to_hit + 8)
    t.eq(result.hit, result.total >= 20)
end)

H.test("no_opportunity_attacks: the status stops Opportunity Attacks only (Addle p. 52)", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "ogre", col = 6, row = 5 } })
    local reactions = require("rules.reactions")
    t.eq(#reactions.opportunity_offers(H.ctx(), H.view("hero"), { col = 3, row = 5 }), 1)
    H.give("foe", "addled", { source = "hero", no_opportunity_attacks = true })
    t.eq(#reactions.opportunity_offers(H.ctx(), H.view("hero"), { col = 3, row = 5 }), 0)
end)

H.test("grapple with free = true spends no attack (Punch and Grab p. 87)", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "bandit", col = 6, row = 5 } })
    H.rig({ { 1 } })
    t.ok(require("rules.actions").grapple(H.ctx(), H.view("hero"), { target = "foe" }, { free = true }))
    t.ok(H.view("foe").conditions.grappled)
    t.eq(H.view("hero").res.action, 1)
end)
