-- What a combatant does on its turn (SRD 5.2.1 p. 13 "Your Turn"; Rules Glossary actions:
-- Attack p. 177, Dash p. 180, Disengage p. 180, Dodge p. 181, Help p. 183, Hide p. 183, Magic
-- p. 184, Ready p. 186, Search p. 187; Unarmed Strike Grapple and Shove p. 190; Grappled p. 182;
-- Extra Attack and Multiattack; weapon properties Light p. 89, mastery Nick and Cleave p. 90;
-- Goblin Nimble Escape p. 284). Class features' own actions are `kind = "feature"`
-- (rules/features/).
-- Influence, Study and Utilize change nothing in these fights and are not offered.
--
-- The Attack action's attacks are tracked in Resources.turn: `attacks_left` (Extra Attack and
-- Multiattack), `attack_group` ("attack" for heroes, "multiattack" or "single" for monsters),
-- `replaced` (Multiattack's "replace one attack"), `light_weapon` / `light_used` / `nick_used`
-- (the Light extra attack), `cleave_from` / `cleave_used`, `loaded` (Loading weapons already fired
-- during this Attack action).

local util = require("rules.util")
local state = require("rules.state")
local grid = require("rules.grid")
local sight = require("rules.sight")
local conditions = require("rules.conditions")
local dice = require("rules.dice")
local damage = require("rules.damage")
local saves = require("rules.saves")
local stats_mod = require("rules.stats")
local attack = require("rules.attack")
local movement = require("rules.movement")
local death = require("rules.death")
local spells = require("rules.spells")
local features = require("rules.features")

local M = {}

local HIDE_DC = 15 -- p. 183
local turn_of = movement.turn_of

local function hostile(a, b) return a.info.side ~= b.info.side end

local function spend(view, resource)
    view.res[resource] = view.res[resource] - 1
    state.put(view, "res")
end

local function has(view, resource) return (view.res[resource] or 0) > 0 end

-- Whether any entry of Stats.bonus_actions (Nimble Escape, Cunning Action) lets `view` take the
-- `option` action ("dash", "disengage", "hide") as a Bonus Action.
local function nimble(view, option)
    for _, entry in pairs(view.stats.bonus_actions or {}) do
        if type(entry) == "table" and util.contains(entry.options or {}, option) then return true end
    end
    return false
end

local function adjacent(a, b) return grid.distance(a, b) <= 5 end

---------------------------------------------------------------- the Attack action

-- How many attacks one Attack action gives with `entry`, and its group.
local function attack_group(view, entry)
    if view.stats.source == "hero" then return view.stats.attacks_per_action or 1, "attack" end
    local multiattack = view.stats.multiattack
    if multiattack and (entry.in_multiattack or entry.replaces_one) then return multiattack.count, "multiattack" end
    return 1, "single"
end

-- Whether `entry` may be the next attack of the Attack action in progress (nil reason) or which
-- economy it uses: returns "continue", "start" or nil, reason.
local function attack_economy(view, entry)
    local turn = turn_of(view)
    if (turn.attacks_left or 0) > 0 then
        if turn.attack_group == "multiattack" then
            if entry.replaces_one then
                if turn.replaced then return nil, "already_replaced" end
            elseif not entry.in_multiattack then
                return nil, "not_in_multiattack"
            end
        elseif turn.attack_group == "single" then
            return nil, "no_attacks_left"
        end
        return "continue"
    end
    if not has(view, "action") then return nil, "no_action" end
    return "start"
end

local function take_attack(view, entry, economy)
    local turn = turn_of(view)
    if economy == "start" then
        local count, group = attack_group(view, entry)
        view.res.action = view.res.action - 1
        turn.attacks_left = count
        turn.attack_group = group
        turn.replaced = false
        turn.loaded = {}
    end
    turn.attacks_left = turn.attacks_left - 1
    if entry.replaces_one then turn.replaced = true end
    if entry.light and not turn.light_weapon then turn.light_weapon = entry.id end
    state.put(view, "res")
end

-- Loading (p. 89): one piece of ammunition from a Loading weapon per Action, Bonus Action or
-- Reaction, however many attacks the Action allows.
local function fired_loading(turn, entry, mode)
    return entry.loading and mode == "ranged" and (turn.loaded or {})[entry.id] == true
end

local function weapon_of(view, action)
    local id = action.attack or action.weapon
    if type(id) == "table" then id = id.id end
    if type(id) ~= "string" then return nil end
    return stats_mod.attack(view.stats, id)
end

local function mode_of(entry, action)
    if action.mode == "melee" or action.mode == "ranged" then return action.mode end
    if action.ranged == true then return "ranged" end
    if action.ranged == false then return "melee" end
    return entry.melee and "melee" or "ranged"
end

function M.attack(ctx, view, action)
    local entry = weapon_of(view, action)
    if not entry then return false, "unknown_weapon" end
    entry = spells.empowered(view, entry)
    local target = action.target and state.get(ctx, action.target)
    if not target then return false, "unknown_target" end
    local mode = entry.save and "melee" or mode_of(entry, action)
    local ok, reason = attack.check(ctx, view, entry, target, mode)
    if not ok then return false, reason end
    -- Reactions to the attack before anything is spent (Redirect Attack): the attack waits.
    if not action.cleave and not action.light and require("rules.reactions").interrupt(ctx, view, action,
        { kind = "attack_declared", attacker = view, target = target, entry = entry, mode = mode }) then
        return true
    end
    -- Sanctuary (p. 159): a failed save turns the attack before anything is spent.
    local ward = spells.sanctuary(ctx, view, target)
    if ward == "refused" then return false, "sanctuary" end
    if ward == "turned" then return true end
    local turn = turn_of(view)
    local opts = { mode = mode, knockout = action.knockout, mastery = action.mastery, push = action.push,
        savage = action.savage, action = action }
    if action.cleave then
        -- Cleave (p. 90): after a melee hit, a second creature within 5 ft of the first and within reach.
        if turn.cleave_used or not turn.cleave_from then return false, "no_cleave" end
        if entry.id ~= turn.cleave_weapon or mode ~= "melee" then return false, "wrong_weapon" end
        local first = state.get(ctx, turn.cleave_from)
        if not first or target.id == first.id or grid.distance(first, target) > 5 then return false, "invalid_target" end
        turn.cleave_used = true
        turn.cleave_from = nil
        state.put(view, "res")
        opts.no_modifier = true
    elseif action.light then
        -- Light (p. 89): one extra attack with a different Light weapon, as a Bonus Action, without
        -- the ability modifier; with Nick (p. 90) it is part of the Attack action, once per turn.
        if turn.light_used or not turn.light_weapon then return false, "no_light_attack" end
        if not entry.light or entry.id == turn.light_weapon then return false, "wrong_weapon" end
        if entry.mastery == "nick" and not turn.nick_used then
            turn.nick_used = true
        elseif has(view, "bonus_action") then
            view.res.bonus_action = view.res.bonus_action - 1
        else
            return false, "no_bonus_action"
        end
        turn.light_used = true
        state.put(view, "res")
        opts.no_modifier = true
    else
        local economy, why = attack_economy(view, entry)
        if not economy then return false, why end
        if economy == "continue" and fired_loading(turn, entry, mode) then return false, "loading" end
        take_attack(view, entry, economy)
        if entry.loading and mode == "ranged" then
            turn.loaded = turn.loaded or {}
            turn.loaded[entry.id] = true
            state.put(view, "res")
        end
    end
    if entry.save then
        attack.save_action(ctx, view, target, entry)
    else
        attack.weapon_attack(ctx, view, target, entry, opts)
    end
    return true
end

-- Free-hand count when tracked, or nil for legacy fixtures that omit hands.
local function free_hands_of(view)
    if view.res.free_hands ~= nil then return view.res.free_hands end
    if view.stats.free_hands ~= nil then return view.stats.free_hands end
    if view.res.hands_full == true or view.stats.hands_full == true then return 0 end
    return nil
end

-- SRD 5.2.1 p. 190 (Unarmed Strike: Grapple): requires at least one free hand not already
-- holding another grappled creature.
local function has_free_hand_to_grapple(ctx, view)
    local hands = free_hands_of(view)
    if hands == nil then return true end
    local holding = 0
    for _, other in ipairs(state.all(ctx)) do
        if not other.conditions.dead and conditions.from(other, "grappled", view.id) then
            holding = holding + 1
        end
    end
    return holding < hands
end

-- Grapple or Shove with an Unarmed Strike (p. 190): the target makes a Strength or Dexterity save
-- (its better bonus) against 8 + STR modifier + PB; it must be no more than one size larger.
local function unarmed_option(ctx, view, action, option, opts)
    local entry = stats_mod.attack(view.stats, "unarmed_strike")
    local target = action.target and state.get(ctx, action.target)
    if not target then return false, "unknown_target" end
    local ok, reason = attack.check(ctx, view, entry, target, "melee")
    if not ok then return false, reason end
    if (util.SIZE_RANK[target.info.size] or 2) > (util.SIZE_RANK[view.info.size] or 2) + 1 then
        return false, "target_too_large"
    end
    if option == "grapple" then
        if conditions.from(target, "grappled", view.id) then return false, "already_grappled" end
        if not has_free_hand_to_grapple(ctx, view) then return false, "no_free_hand" end
    end
    -- `opts.free`: a feature's effect within an attack it already paid for (Grappler's Punch and Grab).
    if not (opts and opts.free) then
        local economy, why = attack_economy(view, entry)
        if not economy then return false, why end
        take_attack(view, entry, economy)
    end
    local dc = 8 + util.modifier(view.stats.abilities.str) + view.stats.proficiency
    local ability = (target.stats.saves.dex or 0) > (target.stats.saves.str or 0) and "dex" or "str"
    local result = saves.roll(ctx, target, ability, dc, { reason = option, source = view.id })
    state.emit(ctx, option, { who = view.id, target = target.id, dc = dc, success = not result.success,
        shove = option == "shove" and (action.shove or "prone") or nil })
    if result.success then return true end
    if option == "grapple" then
        conditions.add(ctx, target, "grappled", { source = view.id, dc = dc })
    elseif action.shove == "push" then
        attack.push(ctx, view, target, 5)
    else
        conditions.add(ctx, target, "prone", { source = view.id })
    end
    return true
end

--- Grapple (`opts = { free = true }` from feature code only: no attack spent, Punch and Grab p. 87).
function M.grapple(ctx, view, action, opts) return unarmed_option(ctx, view, action, "grapple", opts) end
function M.shove(ctx, view, action) return unarmed_option(ctx, view, action, "shove") end

-- Escape a grapple (p. 182): an action, Athletics or Acrobatics against the escape DC.
function M.escape(ctx, view, action)
    local entry = view.conditions.grappled
    if not entry then return false, "not_grappled" end
    local instance = entry.instances[1]
    if action.source then
        instance = conditions.from(view, "grappled", action.source)
        if not instance then return false, "not_grappled_by" end
    end
    if not has(view, "action") then return false, "no_action" end
    spend(view, "action")
    local athletics = stats_mod.check_bonus(view.stats, "str", "athletics")
    local acrobatics = stats_mod.check_bonus(view.stats, "dex", "acrobatics")
    local check = athletics >= acrobatics and saves.check(ctx, view, "str", "athletics", instance.dc, { reason = "escape" })
        or saves.check(ctx, view, "dex", "acrobatics", instance.dc, { reason = "escape" })
    if check.success then
        conditions.remove(ctx, view, "grappled", "escaped", function(i) return i.source == instance.source end)
    end
    return true
end

-- A grapple ends when the grappler is Incapacitated or the two are no longer within its reach
-- (p. 182: 5 ft, or the `reach` of the attack that grappled). A grappler that moves away without
-- dragging it (a move's `drag`) releases it.
function M.release_grapples(ctx)
    for _, view in ipairs(state.all(ctx)) do
        if view.conditions.grappled then
            conditions.remove(ctx, view, "grappled", "released", function(instance)
                local grappler = state.get(ctx, instance.source)
                return not grappler or conditions.incapacitated(grappler)
                    or grid.distance(grappler, view) > (instance.reach or 5)
            end)
        end
    end
end

---------------------------------------------------------------- the other actions

-- action = { path, drag = { ids } }: `drag` names creatures the mover Grapples and drags along
-- (Grappled p. 182; rules/movement.lua).
function M.move(ctx, view, action)
    return movement.move(ctx, view, action.path, action.drag)
end

function M.dash(ctx, view, action)
    local cost = "action"
    if action and action.bonus_action then
        if not nimble(view, "dash") then return false, "no_bonus_dash" end
        cost = "bonus_action"
    end
    if not has(view, cost) then return false, "no_" .. cost end
    spend(view, cost)
    local turn = turn_of(view)
    turn.dashes = (turn.dashes or 0) + 1
    movement.sync(view)
    state.emit(ctx, "dash", { who = view.id, cost = cost, remaining_ft = movement.remaining(view) })
    return true
end

function M.disengage(ctx, view, action)
    local cost = "action"
    if action.bonus_action then
        if not nimble(view, "disengage") then return false, "no_bonus_disengage" end
        cost = "bonus_action"
    end
    if not has(view, cost) then return false, "no_" .. cost end
    spend(view, cost)
    turn_of(view).disengaged = true
    state.put(view, "res")
    state.emit(ctx, "disengage", { who = view.id, cost = cost })
    return true
end

function M.dodge(ctx, view)
    if not has(view, "action") then return false, "no_action" end
    spend(view, "action")
    conditions.add(ctx, view, "dodging", { source = view.id, ends = conditions.next_turn(view, "turn_start") })
    return true
end

-- Help (p. 183) to assist an attack: the next attack roll by an ally against an enemy within 5 ft
-- of the helper, before the helper's next turn starts, has Advantage.
function M.help(ctx, view, action)
    local target = action.target and state.get(ctx, action.target)
    if not target or target.conditions.dead or not hostile(view, target) then return false, "invalid_target" end
    if not adjacent(view, target) then return false, "out_of_reach" end
    if not has(view, "action") then return false, "no_action" end
    spend(view, "action")
    conditions.add(ctx, target, "helped", { source = view.id, ends = conditions.next_turn(view, "turn_start") })
    return true
end

-- Help to stabilize a creature at 0 HP, or first aid for a knocked-out one (DC 10 Medicine, p. 17).
function M.stabilize(ctx, view, action)
    local target = action.target and state.get(ctx, action.target)
    if not target or target.conditions.dead or target.id == view.id then return false, "invalid_target" end
    local knocked_out = target.conditions.knocked_out ~= nil
    if not death.dying(target) and not knocked_out then return false, "not_dying" end
    if not adjacent(view, target) then return false, "out_of_reach" end
    if not has(view, "action") then return false, "no_action" end
    spend(view, "action")
    death.stabilize(ctx, view, target)
    return true
end

-- Shake a creature out of Sleep (p. 163): an action by someone within 5 ft.
function M.wake(ctx, view, action)
    local target = action.target and state.get(ctx, action.target)
    if not target or target.conditions.dead or target.id == view.id then return false, "invalid_target" end
    if not adjacent(view, target) then return false, "out_of_reach" end
    local function slept(i) return i.spell == "sleep" end
    local asleep = false
    for _, name in ipairs({ "unconscious", "incapacitated" }) do
        for _, instance in ipairs(target.conditions[name] and target.conditions[name].instances or {}) do
            if slept(instance) then asleep = true end
        end
    end
    if not asleep then return false, "not_asleep" end
    if not has(view, "action") then return false, "no_action" end
    spend(view, "action")
    conditions.remove(ctx, target, "unconscious", "woken", slept)
    conditions.remove(ctx, target, "incapacitated", "woken", slept)
    state.emit(ctx, "wake", { who = view.id, target = target.id })
    return true
end

-- Whether `view` meets SRD 5.2.1 p. 183 Hide requirements: Heavily Obscured or behind
-- Three-Quarters/Total Cover, and out of every enemy's line of sight.
function M.can_hide(ctx, view)
    if view.conditions.hidden then return false end
    local everyone = state.all(ctx)
    for _, enemy in ipairs(everyone) do
        if hostile(enemy, view) and not enemy.conditions.dead and not enemy.conditions.unconscious then
            local cover = grid.cover(ctx, enemy, view, everyone)
            local covered = (grid.COVER_RANK[cover] or 0) >= grid.COVER_RANK.three_quarters
            local obscured = sight.obscured(ctx, view) or sight.obscured_between(ctx, enemy, view)
                or sight.lighting() == "darkness"
            local obscured_from = obscured and not sight.can_see(ctx, enemy, view)
            if not covered and not obscured_from then
                return false
            end
        end
    end
    return true
end

-- Hide (p. 183): DC 15 Dexterity (Stealth); on a success the Invisible condition, and the check's
-- total is what a Search must reach.
function M.hide(ctx, view, action)
    local cost = "action"
    if action.bonus_action then
        if not nimble(view, "hide") then return false, "no_bonus_hide" end
        cost = "bonus_action"
    end
    if not has(view, cost) then return false, "no_" .. cost end
    if not M.can_hide(ctx, view) then return false, "seen" end
    spend(view, cost)
    local check = saves.check(ctx, view, "dex", "stealth", HIDE_DC, { reason = "hide" })
    if check.success then
        conditions.add(ctx, view, "hidden", { source = "hide", dc = check.total })
        conditions.add(ctx, view, "invisible", { source = "hide" })
    end
    return true
end

-- Search (p. 187): a Wisdom (Perception) check finds hidden enemies whose Stealth total it meets.
function M.search(ctx, view)
    if not has(view, "action") then return false, "no_action" end
    spend(view, "action")
    local check = saves.check(ctx, view, "wis", "perception", nil, { reason = "search" })
    for _, other in ipairs(state.all(ctx)) do
        local hidden = other.conditions.hidden
        if hidden and hostile(view, other) and grid.line_of_sight(view, other) and check.total >= hidden.instances[1].dc then
            conditions.remove(ctx, other, "hidden", "found")
            conditions.remove(ctx, other, "invisible", "found", function(i) return i.source == "hide" end)
            state.emit(ctx, "found", { who = view.id, target = other.id, total = check.total })
        end
    end
    return true
end

-- Ready (p. 186): a melee attack against a hostile creature that enters the reach, taken with the
-- Reaction; it lasts until the start of the readier's next turn.
function M.ready(ctx, view, action)
    local entry = weapon_of(view, action)
    if not entry or not entry.melee or entry.save then return false, "unknown_weapon" end
    if not has(view, "action") then return false, "no_action" end
    spend(view, "action")
    conditions.remove(ctx, view, "readied", "replaced")
    conditions.add(ctx, view, "readied", { source = view.id, attack = entry.id, trigger = "enemy_enters_reach",
        ends = conditions.next_turn(view, "turn_start") })
    return true
end

-- A feature's own action (rules/features/init.lua): { kind = "feature", feature = id, ... }.
function M.feature(ctx, view, action) return features.apply(ctx, view, action) end

function M.stand(ctx, view) return movement.stand(ctx, view) end
function M.drop_prone(ctx, view) return movement.drop_prone(ctx, view) end
function M.cast(ctx, view, action) return spells.cast(ctx, view, action) end
function M.monster_action(ctx, view, action) return require("rules.monster_actions").take(ctx, view, action) end
function M.move_mark(ctx, view, action) return spells.move_mark(ctx, view, action) end

-- Detach a creature attached to you or to a creature within 5 ft (an action).
function M.detach(ctx, view, action)
    local other = type(action.target) == "string" and state.get(ctx, action.target)
    local attached = other and attack.attachment(other)
    local held = attached and state.get(ctx, attached.target)
    if not held then return false, "not_attached" end
    if held.id ~= view.id and grid.distance(view, held) > 5 then return false, "out_of_reach" end
    if not has(view, "action") then return false, "no_action" end
    view.res.action = view.res.action - 1
    state.put(view, "res")
    attack.detach(ctx, other, "pulled_off", view.id)
    return true
end

-- What an Incapacitated creature may still do (p. 184): move, stand, and drop prone (when Speed > 0, p. 14).
M.WHILE_INCAPACITATED = { move = true, stand = true, drop_prone = true }

M.HANDLERS = {
    attack = M.attack, grapple = M.grapple, shove = M.shove, escape = M.escape, move = M.move, dash = M.dash,
    disengage = M.disengage, dodge = M.dodge, help = M.help, stabilize = M.stabilize, medicine = M.stabilize,
    wake = M.wake, hide = M.hide, search = M.search, ready = M.ready, feature = M.feature,
    stand = M.stand, drop_prone = M.drop_prone, cast = M.cast, monster_action = M.monster_action,
    move_mark = M.move_mark, detach = M.detach,
}

---------------------------------------------------------------- legal actions

local function attack_option(ctx, view, entry, target, mode, extra)
    entry = spells.empowered(view, entry)
    if spells.sanctuary_refused(view, target) then return nil end
    local ok, _, info = attack.check(ctx, view, entry, target, mode)
    if not ok then return nil end
    local option = { kind = "attack", weapon = entry.id, attack = entry.id, name = entry.name, target = target.id,
        mode = mode, ranged = mode == "ranged", reach = entry.reach, damage_type = entry.damage_type,
        damage = entry.damage_avg, distance = info.distance, cover = info.cover,
        -- A ranged attack with a Thrown weapon is a throw (p. 89); the weapon's mastery when it has one.
        thrown = mode == "ranged" and entry.thrown == true, mastery = entry.mastery }
    if not entry.save then
        local heavy = attack.heavy_ability(view, entry, mode)
        local advantage, disadvantage = attack.reasons(ctx, view, target,
            { mode = mode, range = entry.range, heavy_ability = heavy })
        option.advantage = #advantage > 0
        option.disadvantage = #disadvantage > 0
    end
    for key, value in pairs(extra or {}) do option[key] = value end
    return option
end

local function attack_options(ctx, view, out)
    local turn = turn_of(view)
    local everyone = state.all(ctx)
    for _, entry in ipairs(view.stats.attacks) do
        local economy = attack_economy(view, entry)
        local modes = {}
        if entry.save or entry.melee then modes[#modes + 1] = "melee" end
        if entry.ranged and not entry.save then modes[#modes + 1] = "ranged" end
        for _, target in ipairs(everyone) do
            if hostile(view, target) and not target.conditions.dead then
                for _, mode in ipairs(modes) do
                    if economy and not (economy == "continue" and fired_loading(turn, entry, mode)) then
                        out[#out + 1] = attack_option(ctx, view, entry, target, mode)
                    end
                    if turn.light_weapon and not turn.light_used and entry.light and entry.id ~= turn.light_weapon
                        and ((entry.mastery == "nick" and not turn.nick_used) or has(view, "bonus_action")) then
                        out[#out + 1] = attack_option(ctx, view, entry, target, mode,
                            { light = true, bonus_action = not (entry.mastery == "nick" and not turn.nick_used) })
                    end
                    if turn.cleave_from and not turn.cleave_used and entry.id == turn.cleave_weapon and mode == "melee"
                        and target.id ~= turn.cleave_from then
                        local first = state.get(ctx, turn.cleave_from)
                        if first and grid.distance(first, target) <= 5 then
                            out[#out + 1] = attack_option(ctx, view, entry, target, mode, { cleave = true })
                        end
                    end
                end
                if economy and entry.id == "unarmed_strike" and attack.check(ctx, view, entry, target, "melee")
                    and (util.SIZE_RANK[target.info.size] or 2) <= (util.SIZE_RANK[view.info.size] or 2) + 1 then
                    if not conditions.from(target, "grappled", view.id) and has_free_hand_to_grapple(ctx, view) then
                        out[#out + 1] = { kind = "grapple", target = target.id }
                    end
                    out[#out + 1] = { kind = "shove", target = target.id, shove = "prone" }
                    out[#out + 1] = { kind = "shove", target = target.id, shove = "push" }
                end
            end
        end
    end
end

-- The actions `view` (the active combatant) may take now.
function M.legal(ctx, view)
    local out = {}
    if view.conditions.dead then
        out[#out + 1] = { kind = "end_turn" }
        return out
    end
    -- The creatures it Grapples, which a move may drag along (the same paths, priced with them).
    local grappled = {}
    for _, other in ipairs(state.all(ctx)) do
        if not other.conditions.dead and conditions.from(other, "grappled", view.id) then grappled[#grappled + 1] = other.id end
    end
    local dragged = #grappled > 0 and movement.dragged(ctx, view, grappled) or nil
    for _, square in ipairs(movement.reachable(ctx, view)) do
        -- `fall_ft`: the move ends in a fall of that many feet (rules/movement.lua).
        out[#out + 1] = { kind = "move", path = square.path, col = square.col, row = square.row, cost = square.cost,
            fall_ft = square.fall_ft }
        local cost = dragged and movement.validate(ctx, view, square.path, dragged)
        if cost then
            out[#out + 1] = { kind = "move", path = square.path, col = square.col, row = square.row, cost = cost,
                drag = grappled, fall_ft = square.fall_ft }
        end
    end
    if view.conditions.prone and movement.speed(view) > 0 and movement.speed(view) // 2 <= movement.remaining(view) then
        out[#out + 1] = { kind = "stand" }
    end
    if not view.conditions.prone and movement.speed(view) > 0 then
        out[#out + 1] = { kind = "drop_prone" }
    end
    -- Incapacitated (p. 184): no action, Bonus Action or Reaction; it may still move and drop prone.
    if conditions.incapacitated(view) then
        out[#out + 1] = { kind = "end_turn" }
        return out
    end
    local turn = turn_of(view)
    local everyone = state.all(ctx)
    attack_options(ctx, view, out)
    local action = has(view, "action")
    if action and movement.speed(view) > 0 then out[#out + 1] = { kind = "dash" } end
    if nimble(view, "dash") and has(view, "bonus_action") and movement.speed(view) > 0 then
        out[#out + 1] = { kind = "dash", bonus_action = true }
    end
    if not turn.disengaged then
        if action then out[#out + 1] = { kind = "disengage" } end
        if nimble(view, "disengage") and has(view, "bonus_action") then
            out[#out + 1] = { kind = "disengage", bonus_action = true }
        end
    end
    if action and not view.conditions.dodging then out[#out + 1] = { kind = "dodge" } end
    if (action or (nimble(view, "hide") and has(view, "bonus_action"))) and M.can_hide(ctx, view) then
        if action then out[#out + 1] = { kind = "hide" } end
        if nimble(view, "hide") and has(view, "bonus_action") then out[#out + 1] = { kind = "hide", bonus_action = true } end
    end
    if action then
        local hidden_enemy = false
        for _, other in ipairs(everyone) do
            if hostile(view, other) and other.conditions.hidden then hidden_enemy = true end
            if other.id ~= view.id and not other.conditions.dead and adjacent(view, other) then
                if hostile(view, other) then
                    out[#out + 1] = { kind = "help", target = other.id }
                elseif death.dying(other) or other.conditions.knocked_out then
                    out[#out + 1] = { kind = "stabilize", target = other.id }
                else
                    local asleep = false
                    for _, cname in ipairs({ "unconscious", "incapacitated" }) do
                        for _, inst in ipairs(other.conditions[cname] and other.conditions[cname].instances or {}) do
                            if inst.spell == "sleep" then asleep = true end
                        end
                    end
                    if asleep then out[#out + 1] = { kind = "wake", target = other.id } end
                end
            end
        end
        if hidden_enemy then out[#out + 1] = { kind = "search" } end
        for _, entry in ipairs(view.stats.attacks) do
            if entry.melee and not entry.save and not view.conditions.readied then
                out[#out + 1] = { kind = "ready", attack = entry.id, weapon = entry.id }
            end
        end
        if view.conditions.grappled then out[#out + 1] = { kind = "escape" } end
        -- Detach an attached creature from yourself or from a creature within 5 ft (Stirge, p. 329).
        for _, other in ipairs(everyone) do
            local attached = attack.attachment(other)
            local held = attached and state.get(ctx, attached.target)
            if held and (held.id == view.id or grid.distance(view, held) <= 5) then
                out[#out + 1] = { kind = "detach", target = other.id }
            end
        end
    end
    features.offers(ctx, view, out)
    require("rules.monster_actions").offers(ctx, view, out)
    for _, option in ipairs(spells.options(ctx, view)) do out[#out + 1] = option end
    out[#out + 1] = { kind = "end_turn" }
    return out
end

return M
