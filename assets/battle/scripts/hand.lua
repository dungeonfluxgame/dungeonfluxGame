-- Phone control of heroes (planning/battle-lua.md, "Handheld control"). A controlled hero's
-- decisions come from its player's phone, never from tactics, and it waits for them: there is no
-- timeout default (owner rule, 2026-12-08).
--
-- All state is the ECS resource `battle.hand`, so a live reload or a replay keeps it:
--   controlled[id] = true                  heroes a phone plays (the host writes it)
--   queued[id] = { option, stamp }          a phone's choice, the index into the offered list (the host writes it)
--   waiting = { id, stamp, offered }        the combatant waiting for its phone and the legal list it was shown
--   stamp                                    the last stamp handed out; each new wait takes the next one
--   chosen = { id, option, stamp }          a checked choice, for `tactics.choose` to return
--   played = { id, stamp }                  the last choice `tactics.choose` returned
--   refused = { id, stamp, option, reason } the last choice refused, for the phone to show
--   draw_waiting = { id, kind, count, sides, stamp }  a hero's dice draw waiting for its phone's roll
--                                           (written and cleared by the Rust runtime, not by this script)
--   rolled[id] = stamp                       the phone has rolled (the host writes it)

local M = {}

local RESOURCE = "battle.hand"

local function read()
    local hand = ecs.get_resource(RESOURCE) or {}
    hand.controlled = hand.controlled or {}
    hand.queued = hand.queued or {}
    hand.stamp = hand.stamp or 0
    return hand
end

local function write(hand) ecs.set_resource(RESOURCE, hand) end

-- Whether two values are the same once stored: tables compare field by field with their keys as
-- text, since a table read back from the ECS may have text keys where the original had numbers.
local function same(a, b)
    if type(a) ~= "table" or type(b) ~= "table" then return a == b end
    local keyed = {}
    for key, value in pairs(b) do keyed[tostring(key)] = value end
    local count = 0
    for key, value in pairs(a) do
        count = count + 1
        if not same(value, keyed[tostring(key)]) then return false end
    end
    for _ in pairs(keyed) do count = count - 1 end
    return count == 0
end

-- Why `queued` cannot be played against `waiting` and the legal list `offered` now, or nil.
local function refusal(id, queued, waiting, offered)
    if not waiting or waiting.id ~= id or queued.stamp ~= waiting.stamp then return "stale" end
    local option = math.tointeger(queued.option)
    if not option or option < 1 or option > #offered then return "unknown_option" end
    if not same(offered[option], (waiting.offered or {})[option]) then return "changed" end
    return nil
end

--- Whether a phone plays `id`.
function M.controls(id)
    return read().controlled[id] == true
end

--- Called each tick for the combatant to act, with its legal list. True when the tick must wait:
--- a controlled combatant with no choice queued (its wait is published once, with a new stamp), or
--- a queued choice refused (the wait stays). False when tactics decide: the combatant is not
--- controlled, or its checked choice is ready for `tactics.choose`.
function M.hold(id, offered)
    local hand = read()
    if not hand.controlled[id] then
        if hand.waiting and hand.waiting.id == id then
            hand.waiting = nil
            write(hand)
        end
        return false
    end
    local queued = hand.queued[id]
    if queued then
        hand.queued[id] = nil
        local reason = refusal(id, queued, hand.waiting, offered)
        if reason then
            hand.refused = { id = id, stamp = queued.stamp, option = queued.option, reason = reason }
            host.log("hand_refused", { id = id, stamp = tostring(queued.stamp), option = tostring(queued.option),
                reason = reason })
            write(hand)
            return true
        end
        hand.chosen = { id = id, option = math.tointeger(queued.option), stamp = queued.stamp }
        hand.waiting, hand.refused = nil, nil
        write(hand)
        return false
    end
    if hand.waiting and hand.waiting.id == id then return true end
    hand.stamp = hand.stamp + 1
    hand.waiting = { id = id, stamp = hand.stamp, offered = offered }
    host.log("hand_waiting", { id = id, stamp = hand.stamp, options = #offered })
    write(hand)
    return true
end

--- The checked choice for `id` from `actions` (the list `hold` checked it against), taken once;
--- nil when there is none.
function M.take(id, actions)
    local hand = ecs.get_resource(RESOURCE)
    local chosen = hand and hand.chosen
    if not chosen or chosen.id ~= id then return nil end
    hand.chosen = nil
    hand.played = { id = id, stamp = chosen.stamp }
    write(hand)
    return actions[chosen.option]
end

--- The choice `id` played was refused by the rules when applied: the phone is told why, and the
--- next tick publishes a new wait.
function M.refuse(id, reason)
    local hand = read()
    local stamp = hand.played and hand.played.id == id and hand.played.stamp or nil
    hand.refused = { id = id, stamp = stamp, reason = tostring(reason) }
    host.log("hand_refused", { id = id, stamp = tostring(stamp), reason = tostring(reason) })
    write(hand)
end

return M
