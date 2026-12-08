-- Reactions during a move: Opportunity Attacks (SRD 5.2.1 p. 15) and readied attacks (Ready
-- action, p. 186). A reaction refreshes at the start of the reactor's own turn (p. 186).
-- Reactions before an action resolves (M.interrupt: an attack about to be rolled, a spell about to
-- be cast) and the Legendary Action window between turns (rules/legendary.lua) use the same pause,
-- `turn.pending`.

local util = require("rules.util")
local state = require("rules.state")
local grid = require("rules.grid")
local sight = require("rules.sight")
local conditions = require("rules.conditions")

local M = {}

local function can_react(reactor)
    return not conditions.incapacitated(reactor) and (reactor.res.reaction or 0) > 0
        and not conditions.any_instance(reactor, "no_reactions")
end

-- Agile and Flyby (stat-block traits): the mover doesn't provoke Opportunity Attacks. Disclosed:
-- flight is not modelled, so Flyby always applies.
local function provokes(mover)
    local traits = mover.stats.features or {}
    return not (traits.agile or traits.flyby)
end

-- A status with `no_opportunity_attacks` (Open Hand's Addle, p. 52) stops the reactor's Opportunity
-- Attacks only; `no_reactions` stops every reaction.
local function can_opportunity(reactor)
    return not conditions.any_instance(reactor, "no_opportunity_attacks")
end

local function order_of(ctx)
    local turn = state.turn()
    local out = {}
    for _, id in ipairs(turn and turn.order or {}) do
        local view = state.get(ctx, id)
        if view then out[#out + 1] = view end
    end
    return out
end

-- Reactors whose reach the mover leaves by stepping to `square`. The reach is that of the melee
-- attack the reactor would use (a weapon with Reach, the Troll's Rend, the Hill Giant's Tree Club).
-- `dragged` lists the ids the mover drags along: they move with it, so it doesn't leave their reach.
function M.opportunity_offers(ctx, mover, square, dragged)
    local offers = {}
    local along = util.set(dragged)
    for _, reactor in ipairs(order_of(ctx)) do
        if not along[reactor.id] and reactor.info.side ~= mover.info.side and can_react(reactor) and can_opportunity(reactor) and provokes(mover)
            and sight.can_see(ctx, reactor, mover) then
            local now = grid.distance(reactor, mover)
            local after = grid.distance_between(square.col, square.row, grid.width(mover.info.size),
                reactor.pos.col, reactor.pos.row, grid.width(reactor.info.size))
            local attacks = {}
            local attack = require("rules.attack")
            for _, entry in ipairs(reactor.stats.attacks) do
                local reach = entry.reach or 5
                if entry.melee and not entry.save and now <= reach and after > reach
                    and attack.check(ctx, reactor, entry, mover, "melee") then
                    attacks[#attacks + 1] = entry.id
                end
            end
            if #attacks > 0 then
                offers[#offers + 1] = { reactor = reactor.id, kind = "opportunity", target = mover.id, attacks = attacks }
            end
        end
    end
    -- Hook reaction_offers: features and spells offer reactions to a creature about to step (Sentinel ...).
    M.hooked_offers(ctx, { kind = "leaving_square", mover = mover,
        from = { col = mover.pos.col, row = mover.pos.row }, to = { col = square.col, row = square.row } }, offers)
    return offers
end

--- Append the reaction offers of features and of spell code (rules/spells.lua reaction_offers) to
--- `event`. A spell's offer is `{ reactor, kind = "reaction", spell, level, target }`; its choice is
--- `{ kind = "cast", spell, level, target, reaction = true }`, cast through spells.cast_reaction.
--- A spell offer that names no `reactor` can't be answered and is left out.
function M.hooked_offers(ctx, event, offers)
    require("rules.features").reaction_offers(ctx, event, offers)
    local spell_offers = {}
    require("rules.spells").reaction_offers(ctx, event, spell_offers)
    for _, offer in ipairs(spell_offers) do
        if offer.reactor then offers[#offers + 1] = offer end
    end
end

-- Answer a spell's reaction offer with its `cast` choice. Returns true, or false and a reason.
local function cast_offered(ctx, reactor, action, offer)
    if not offer.spell or action.spell ~= offer.spell then return false, "wrong_reaction" end
    return require("rules.spells").cast_reaction(ctx, reactor, offer.spell,
        { target = offer.target, level = action.level or offer.level })
end

-- Readied attacks whose trigger ("a hostile creature enters my reach") the step just met.
function M.readied_offers(ctx, mover, before)
    local offers = {}
    local attack = require("rules.attack")
    for _, reactor in ipairs(order_of(ctx)) do
        local readied = reactor.conditions.readied
        if readied and reactor.info.side ~= mover.info.side and can_react(reactor) then
            local entry = require("rules.stats").attack(reactor.stats, readied.instances[1].attack)
            local reach = entry and (entry.reach or 5) or 0
            local was = grid.distance_between(before.col, before.row, grid.width(mover.info.size),
                reactor.pos.col, reactor.pos.row, grid.width(reactor.info.size))
            if entry and grid.distance(reactor, mover) <= reach and was > reach
                and attack.check(ctx, reactor, entry, mover, "melee") then
                offers[#offers + 1] = { reactor = reactor.id, kind = "readied", target = mover.id, attacks = { entry.id } }
            end
        end
    end
    return offers
end

-- The reaction choices open to `id` now (for rules.legal_actions).
function M.choices(ctx, id)
    local turn = state.turn()
    local pending = turn and turn.pending
    if not pending or not pending.offers or not pending.offers[1] or pending.offers[1].reactor ~= id then return {} end
    local offer = pending.offers[1]
    local reactor = state.get(ctx, id)
    local out = {}
    if offer.kind == "legendary" then out = require("rules.legendary").options(ctx, reactor) end
    if offer.kind == "feature" then
        out[#out + 1] = { kind = "feature", feature = offer.feature, target = offer.target, reaction = true }
    end
    if offer.spell then
        out[#out + 1] = { kind = "cast", spell = offer.spell, level = offer.level, target = offer.target, reaction = true }
    end
    for _, attack_id in ipairs(offer.attacks or {}) do
        local entry = require("rules.stats").attack(reactor.stats, attack_id)
        out[#out + 1] = { kind = offer.kind, attack = attack_id, weapon = attack_id, target = offer.target,
            mode = "melee", damage_type = entry.damage_type, damage = entry.damage_avg, ranged = false,
            reaction = true }
    end
    out[#out + 1] = { kind = "decline", target = offer.target, reaction = true }
    return out
end

-- Answer the first offer: { kind = "opportunity" | "readied", attack = id, knockout } or
-- { kind = "decline" }.
function M.respond(ctx, reactor, action)
    local turn = state.turn()
    local pending = turn and turn.pending
    if not pending or not pending.offers or #pending.offers == 0 then return false, "no_pending_reaction" end
    local offer = pending.offers[1]
    if offer.reactor ~= reactor.id then return false, "not_your_reaction" end
    if pending.between_turns then return M.respond_between_turns(ctx, reactor, action, offer) end
    if pending.interrupt then return M.respond_interrupt(ctx, reactor, action, offer) end
    local mover = state.get(ctx, offer.target)
    if action.kind == "feature" then
        -- A feature's reaction (rules/features/HOOKS.md): its apply gets the offer as `action.offer`.
        if offer.kind ~= "feature" or action.feature ~= offer.feature then return false, "wrong_reaction" end
        local answer = {}
        for key, value in pairs(action) do answer[key] = value end
        answer.offer = offer
        local ok, reason = require("rules.features").apply(ctx, reactor, answer)
        if not ok then return false, reason end
    elseif action.kind == "cast" then
        local ok, reason = cast_offered(ctx, reactor, action, offer)
        if not ok then return false, reason end
    elseif action.kind ~= "decline" then
        if action.kind ~= offer.kind then return false, "wrong_reaction" end
        local attack_id = action.attack or action.weapon
        if not util.contains(offer.attacks, attack_id) then return false, "attack_not_offered" end
        local spells = require("rules.spells")
        local entry = spells.empowered(reactor, require("rules.stats").attack(reactor.stats, attack_id))
        -- Sanctuary (p. 159): a failed save turns the attack; the reaction is not spent and the
        -- offer is answered.
        local ward = spells.sanctuary(ctx, reactor, mover)
        if ward == "refused" then return false, "sanctuary" end
        if ward == nil then
            reactor.res.reaction = 0
            state.put(reactor, "res")
            state.emit(ctx, offer.kind == "readied" and "readied_attack" or "opportunity_attack",
                { reactor = reactor.id, target = mover.id, attack = attack_id })
            local result, reason = require("rules.attack").weapon_attack(ctx, reactor, mover, entry,
                { mode = "melee", knockout = action.knockout, mastery = action.mastery, spend = "reaction",
                    opportunity = offer.kind == "opportunity" })
            if not result then return false, reason end
            if offer.kind == "readied" then conditions.remove(ctx, reactor, "readied", "used") end
        end
    else
        state.emit(ctx, "reaction_declined", { reactor = reactor.id, target = mover.id, reaction = offer.kind })
    end
    turn = state.turn()
    pending = turn.pending
    table.remove(pending.offers, 1)
    local movement = require("rules.movement")
    if movement.speed(mover) == 0 or require("rules.outcome").decided(ctx) then
        -- A creature that drops stops moving; the rest of its path is cancelled.
        turn.pending = nil
        state.set_turn(turn)
        state.emit(ctx, "move_cancelled", { who = mover.id, at = mover.pos })
        return true
    end
    state.set_turn(turn)
    if #pending.offers == 0 then
        local after_step = pending.after_step
        pending.after_step = nil
        pending.offers = nil
        turn.pending = pending
        state.set_turn(turn)
        movement.continue(ctx, not after_step)
    end
    return true
end

--- Before an action resolves, with nothing spent yet: offer the reactions features make to `event`
--- (`{ kind = "attack_declared", attacker, target, entry, mode }`; `{ kind = "spell_cast", caster,
--- spell, level, targets, point }` for G's casts). When any is offered the action pauses
--- (`turn.pending = { interrupt = { actor, action }, offers }`) and this returns true; after the
--- last answer the action is applied again with `reacted = true` (a reaction's apply may set
--- `action.offer.retarget = <id>` to change its target: Redirect Attack). An action that carries
--- `reacted` is not paused again.
function M.interrupt(ctx, actor, action, event)
    if action.reacted then return false end
    local offers = {}
    M.hooked_offers(ctx, event, offers)
    local open = {}
    for _, offer in ipairs(offers) do
        local reactor = state.get(ctx, offer.reactor)
        if reactor and can_react(reactor) then open[#open + 1] = offer end
    end
    if #open == 0 then return false end
    local turn = state.turn()
    turn.pending = { interrupt = { actor = actor.id, action = util.copy(action) }, offers = open }
    state.set_turn(turn)
    for _, offer in ipairs(open) do
        state.emit(ctx, "reaction_offer", { reactor = offer.reactor, reaction = offer.feature or offer.spell or offer.kind,
            actor = actor.id, event = event.kind })
    end
    return true
end

-- Answer a reaction before an action resolves; after the last answer the action goes on.
function M.respond_interrupt(ctx, reactor, action, offer)
    if action.kind == "feature" then
        if offer.kind ~= "feature" or action.feature ~= offer.feature then return false, "wrong_reaction" end
        local answer = util.copy(action)
        answer.offer = offer
        local ok, reason = require("rules.features").apply(ctx, reactor, answer)
        if not ok then return false, reason end
    elseif action.kind == "cast" then
        local ok, reason = cast_offered(ctx, reactor, action, offer)
        if not ok then return false, reason end
    elseif action.kind == "decline" then
        state.emit(ctx, "reaction_declined", { reactor = reactor.id, reaction = offer.feature or offer.kind })
    else
        return false, "wrong_reaction"
    end
    local turn = state.turn()
    local pending = turn.pending
    table.remove(pending.offers, 1)
    if offer.retarget then pending.interrupt.action.target = offer.retarget end
    if #pending.offers > 0 then
        state.set_turn(turn)
        return true
    end
    turn.pending = nil
    state.set_turn(turn)
    local resume = pending.interrupt
    local actor = state.get(ctx, resume.actor)
    if not actor or actor.conditions.dead or require("rules.outcome").decided(ctx) then return true end
    resume.action.reacted = true
    local handler = require("rules.actions").HANDLERS[resume.action.kind]
    local ok, reason = handler(ctx, actor, resume.action)
    if not ok then state.emit(ctx, "action_refused", { who = actor.id, kind = resume.action.kind, reason = reason }) end
    return true
end

-- Answer a Legendary Action window (rules/legendary.lua); after its last offer the next turn starts.
function M.respond_between_turns(ctx, reactor, action, offer)
    if action.kind == "legendary" and offer.kind == "legendary" then
        local ok, reason = require("rules.legendary").take(ctx, reactor, action)
        if not ok then return false, reason end
    elseif action.kind == "decline" then
        state.emit(ctx, "reaction_declined", { reactor = reactor.id, reaction = offer.kind })
    else
        return false, "wrong_reaction"
    end
    local turn = state.turn()
    table.remove(turn.pending.offers, 1)
    if #turn.pending.offers == 0 or require("rules.outcome").decided(ctx) then
        turn.pending = nil
        state.set_turn(turn)
        if not require("rules.outcome").decided(ctx) then require("rules.turn").next(ctx) end
        return true
    end
    state.set_turn(turn)
    return true
end

-- Decline every open offer (the turn is ending, or the reactors cannot answer).
function M.decline_all(ctx)
    local guard = 0
    while true do
        local turn = state.turn()
        local pending = turn and turn.pending
        if not pending or not pending.offers or #pending.offers == 0 then return end
        guard = guard + 1
        assert(guard <= 1024, "pending reactions never settled")
        local reactor = state.get(ctx, pending.offers[1].reactor)
        M.respond(ctx, reactor, { kind = "decline" })
    end
end

return M
