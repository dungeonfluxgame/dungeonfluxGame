-- Legendary Actions (SRD 5.2.1 "Monsters", p. 255): a monster with `legendary = { uses,
-- uses_in_lair, actions = { ... } }` may, immediately after another creature's turn, expend uses to
-- take one of its legendary actions; it regains them all at the start of its own turn
-- (Resources.uses.legendary_actions, recharge "turn"). In its lair (the encounter entry's
-- `in_lair = true`) it has `uses_in_lair`.
--
-- The window between turns is a pause like a reaction's: `turn.pending = { between_turns = <id
-- whose turn ended>, offers = { { reactor = <monster>, kind = "legendary" } } }`, one offer per
-- monster in initiative order. The monster answers with a `legendary` option from
-- `rules.legal_actions` or `{ kind = "decline" }`; when the last offer is answered the next turn
-- starts.
--
-- A legendary action entry: `{ id, name, cost (default 1), attack = <its attack id> }`,
-- `{ uses_action = <its stat-block action id> }` or its own save fields like an `actions` entry
-- (rules/monster_actions.lua). Other entries (moves, healing, temporary Hit Points) are not offered.
-- Options: `{ kind = "legendary", legendary = id, cost, target | toward | point, attack, mode,
-- foes, allies, damage }`.

local util = require("rules.util")
local state = require("rules.state")
local conditions = require("rules.conditions")
local features = require("rules.features")
local monster_actions = require("rules.monster_actions")

local M = {}

M.USES = "legendary_actions"

local function hostile(a, b) return a.info.side ~= b.info.side end

local function cost_of(entry) return entry.cost or 1 end

-- The stat-block action a legendary entry runs as (its own fields, or `uses_action`'s), or nil.
local function action_of(view, entry)
    if entry.uses_action then return monster_actions.entry_of(view, entry.uses_action) end
    if monster_actions.runnable(entry) then return entry end
    return nil
end

--- The legendary options of `view` now (uses left, any target).
function M.options(ctx, view)
    local out = {}
    local legendary = view.stats.legendary
    if not legendary or view.conditions.dead or conditions.incapacitated(view) then return out end
    local left = features.left(view, M.USES)
    local attack = require("rules.attack")
    local stats = require("rules.stats")
    for _, entry in ipairs(legendary.actions or {}) do
        local cost = cost_of(entry)
        if cost <= left then
            local base = { kind = "legendary", legendary = entry.id, name = entry.name, cost = cost }
            if entry.attack then
                local weapon = stats.attack(view.stats, entry.attack)
                for _, target in ipairs(state.all(ctx)) do
                    if weapon and hostile(view, target) and not target.conditions.dead then
                        local mode = weapon.melee and "melee" or "ranged"
                        if attack.check(ctx, view, weapon, target, mode) then
                            local option = util.copy(base)
                            option.attack, option.target, option.mode = entry.attack, target.id, mode
                            option.damage, option.damage_type = weapon.damage_avg, weapon.damage_type
                            option.foes, option.allies = { target.id }, {}
                            out[#out + 1] = option
                        end
                    end
                end
            else
                local action = action_of(view, entry)
                if action then monster_actions.aimed(ctx, view, action, base, out) end
            end
        end
    end
    return out
end

--- After `after_id`'s turn: open the window for every other monster with a legendary option.
--- Returns true when the next turn waits on it.
function M.open(ctx, after_id)
    if require("rules.outcome").decided(ctx) then return false end
    local turn = state.turn()
    local offers = {}
    for _, id in ipairs(turn.order) do
        local view = state.get(ctx, id)
        if view and id ~= after_id and #M.options(ctx, view) > 0 then
            offers[#offers + 1] = { reactor = id, kind = "legendary" }
        end
    end
    if #offers == 0 then return false end
    turn.pending = { between_turns = after_id, offers = offers }
    state.set_turn(turn)
    local monsters = {}
    for _, offer in ipairs(offers) do monsters[#monsters + 1] = offer.reactor end
    state.emit(ctx, "legendary_window", { after = after_id, monsters = monsters })
    return true
end

--- Take the legendary option `action` (from M.options). Returns true, or false and a reason.
function M.take(ctx, view, action)
    local entry = nil
    for _, candidate in ipairs(view.stats.legendary and view.stats.legendary.actions or {}) do
        if candidate.id == action.legendary then entry = candidate end
    end
    if not entry then return false, "unknown_legendary_action" end
    local cost = cost_of(entry)
    if features.left(view, M.USES) < cost then return false, "no_legendary_uses" end
    local function pay()
        features.spend(view, M.USES, cost)
        state.emit(ctx, "legendary_action", { who = view.id, legendary = entry.id, name = entry.name, cost = cost,
            uses_left = features.left(view, M.USES) })
    end
    if entry.attack then
        local attack = require("rules.attack")
        local weapon = require("rules.stats").attack(view.stats, entry.attack)
        local target = action.target and state.get(ctx, action.target)
        if not weapon or not target then return false, "invalid_target" end
        local mode = action.mode or (weapon.melee and "melee" or "ranged")
        local ok, reason = attack.check(ctx, view, weapon, target, mode)
        if not ok then return false, reason end
        pay()
        attack.weapon_attack(ctx, view, target, weapon, { mode = mode, spend = "legendary" })
        return true
    end
    local stat_action = action_of(view, entry)
    if not stat_action then return false, "not_modelled" end
    return monster_actions.resolve(ctx, view, stat_action, action, pay, { legendary = entry.id })
end

return M
