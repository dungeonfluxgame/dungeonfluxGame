-- Battle choreography: which motion each rules event shows (planning/battle-lua.md, "Motion
-- cues"). `turns.tick` calls `M.tick()` after each tick; it reads the feed's new events and
-- cues motions for them through `host.motion`. Motion only shows what the rules decided: this
-- module reads event fields, ids and data, rolls no dice and changes no battle state besides
-- its own bookmark (`battle.motions`). Edit `M.CHOICES` to change what plays; a save reloads it.

local M = {}

-- The event and current equipment determine which moves are compatible.
-- Shuffle within a group. Keep priorities between groups (e.g. fall vs death).
M.CHOICES = {
    -- An attack roll's blow, by the attack's own facts (`ranged`, `thrown`, `heavy`) and whether
    -- the attacker holds a weapon.
    attack = {
        melee = {
            { move = "strike", direction = "right_to_left" },
            { move = "strike", direction = "left_to_right" },
            { move = "strike", direction = "down" },
            { move = "thrust" },
            { move = "slash" },
        },
        -- Keep this curved silhouette moving across the frame at contact.
        scimitar = {
            { move = "strike", direction = "right_to_left" },
            { move = "strike", direction = "left_to_right" },
            { move = "slash" },
            { move = "strike", direction = "down" },
        },
        heavy = {
            { move = "heavy" },
            { move = "strike", direction = "down" },
            { move = "two_handed_swing" },
            { move = "slash" },
        },
        unarmed = {
            { move = "jab" },
            { move = "hook" },
            { move = "cross" },
            { move = "uppercut" },
            { move = "unarmed_strike" },
        },
        thrown = { { move = "overhand_throw" }, { move = "sidearm_throw" }, { move = "thrown_weapon" } },
        -- At close range a thrown-class item stays in the hand. Never
        -- borrow a release from the thrown or bow families for this case.
        close = { { move = "thrust" }, { move = "opportunity_strike" } },
        ranged = { { move = "loose" }, { move = "aim_and_fire" }, { move = "bow_shot" } },
    },
    -- A miss: the kinds of answer (host.motion.answers) the target prefers, by the attack.
    miss = { melee = { "parry", "dodge" }, ranged = { "dodge", "parry" } },
    -- A hit that leaves the target up: a stagger when it takes at least this share of its
    -- maximum hit points, else a flinch; from the side the blow came from.
    hit = { stagger_share = 0.25, light = "flinch", heavy = "stagger" },
    -- The side of the target a blow comes from, by the blow's move (the fighters face each
    -- other, so a cut from the attacker's right reaches the target's left); any other: front.
    side = { strike_right_to_left = "left", strike_left_to_right = "right", hook = "left" },
    -- Dropping to 0 hit points: dying, or down and making death saves.
    drop = {
        dead = { { move = "death_collapse" }, { move = "knockdown" } },
        down = { { move = "knockdown" }, { move = "death_collapse" } },
    },
    -- Standing up from Prone.
    stand = { { move = "get_up_from_front" }, { move = "get_up_from_back" } },
    -- The battle's end: each creature of the winning side still up.
    victory = { { move = "victory" }, { move = "taunt_flex_arms" } },
    -- A spell: the first rule whose `when` fields the spell's data has plays. `when` names data
    -- fields (`heal`, `attack`, `save`, `concentration`), `range` their value, `area` the area's
    -- shape. A rule gives moves to try, or a `host.motion.spells` query (hands, direction,
    -- effort, needs_free_hand) whose answers are tried.
    spells = {
        { when = { "heal" }, moves = { { move = "heal" } } },
        { range = "touch", moves = { { move = "touch_spell" } } },
        { area = "cone", moves = { { move = "cone_spell" } } },
        { when = { "concentration" }, chant = true },
        { when = { "ritual" }, chant = true },
        { range = "self", area = "cube", when = { "damage" }, moves = { { move = "spell_ground_slam" } } },
        { range = "self", query = { direction = "around" } },
        { when = { "concentration" }, query = { effort = "channel" } },
        { when = { "attack" }, query = { direction = "forward", effort = "quick" } },
        { when = { "save" }, query = { direction = "forward", hands = "two" } },
        { query = { direction = "forward" } },
        { moves = { { move = "spell_bolt" } } },
    },
}

local BOOKMARK = "battle.motions"

local function view_of(id)
    local state = require("rules.state")
    return state.get(state.new_ctx(), id)
end

-- Use the active form, including summons and shape changes. Earlier
-- checkpoints predate Stats.body and still identify their stat block by ref.
local function uses_humanoid_rig(view)
    if not view or view.info.token then return false end
    local stats = view.stats
    if stats.body then return stats.body == "humanoid" end
    if stats.source ~= "monster" then return true end
    local block = require("data.monsters")[stats.ref]
    return block ~= nil and block.body == "humanoid"
end

-- Whether `id` is on its feet: a creature down or Prone answers no blow.
local function standing(id)
    local view = view_of(id)
    return uses_humanoid_rig(view) and (view.health.hp or 0) > 0 and not view.conditions.prone
        and not view.conditions.unconscious and not view.conditions.dead
        and not view.conditions.paralyzed and not view.conditions.petrified
        and not view.conditions.stunned
end

local function copy(spec, extra)
    local made = {}
    for key, value in pairs(spec) do made[key] = value end
    for key, value in pairs(extra or {}) do made[key] = value end
    return made
end

-- Deterministic presentation randomness, separate from host.roll. Include
-- the actual participants and equipment so simultaneous attacks need no
-- shared draw counter. Lua 5.4 integer operations wrap on overflow.
local function draw(key, count)
    local h = 2166136261
    for i = 1, #key do h = ((h ~ key:byte(i)) * 16777619) & 0xffffffff end
    h = ((h ~ (h >> 16)) * 0x7feb352d) & 0xffffffff
    h = ((h ~ (h >> 15)) * 0x846ca68b) & 0xffffffff
    return 1 + (h ~ (h >> 16)) % count
end

local function salt(actor, class, extra)
    local config = ecs.get_resource("battle.config") or {}
    return table.concat({ tostring(config.seed or 0), actor, class or "", extra.weapon or "",
        extra.target or "", tostring(extra.event) }, "|")
end

-- The second overhead variant folds the attacker below the defender's hands.
local excluded = { overhead_strike = 2 }

-- Refill once even if a reload left only untimed defences in the old bag.
-- Use the peak of the exact recording that plays against this blow.
local function next_take(item, class, key, release)
    local info, previous = item.info, item.previous
    local bag = previous and previous.takes == info.takes and copy(previous.remaining or {}) or {}
    for pass = 1, 2 do
        if pass == 2 then
            for take = 0, info.takes - 1 do bag[#bag + 1] = take end
        end
        while #bag > 0 do
            local index = draw(key, #bag)
            if previous and #bag > 1 and bag[index] == previous.take then
                index = index % #bag + 1
            end
            local take = table.remove(bag, index)
            if take ~= excluded[info.clip] then
                if not release then return take, bag end
                local answer = host.motion.info(class, item.move, take)
                if answer and answer.release_ms then
                    return take, bag, math.max(0, release - answer.release_ms)
                end
            end
        end
    end
end

-- Prefer the least-used move, breaking ties by response type (for looping condition holds,
-- prefer priority first so immobilizing conditions keep their canonical stance while still
-- varying takes). At the boundary between shuffles, avoid the move just played.
local function choose(candidates, last, key)
    local has_loop = false
    for _, item in ipairs(candidates) do
        if item.spec.loop then has_loop = true; break end
    end
    local pool, fewest, priority = {}, math.huge, math.huge
    for i, item in ipairs(candidates) do
        local keep = has_loop or #candidates == 1 or not item.previous or item.previous.seq ~= last
        if keep then
            local rank = item.spec.priority or 1
            local better = has_loop
                and (rank < priority or (rank == priority and item.uses < fewest))
                or (not has_loop and (item.uses < fewest or (item.uses == fewest and rank < priority)))
            if better then
                pool, fewest, priority = {}, item.uses, rank
            end
            if item.uses == fewest and rank == priority then pool[#pool + 1] = i end
        end
    end
    if #pool > 0 then return table.remove(candidates, pool[draw(key, #pool)]) end
end

-- Fixed feed intervals and aliases (loose / bow_shot) must not pin a
-- multiattack to one file. Track the take-zero clip for each actor.
local function varied(history, actor, class, list, extra, release)
    local used = history[actor] or {}
    local candidates, seen, last = {}, {}, nil
    local key = salt(actor, class, extra)
    for _, spec in ipairs(list) do
        local move = spec.direction and (spec.move .. "_" .. spec.direction) or spec.move
        local ok, info = pcall(host.motion.info, class, move)
        if not ok then
            host.log("motion_error", { actor = actor, class = class, move = move, err = tostring(info) })
        elseif info and info.action and not seen[info.clip] then
            seen[info.clip] = true
            local previous = used[info.clip]
            if previous and (not last or previous.seq > last) then last = previous.seq end
            candidates[#candidates + 1] = { info = info, move = move, spec = spec, previous = previous,
                uses = previous and (previous.uses or 1) or 0 }
        end
    end
    while #candidates > 0 do
        local item = choose(candidates, last, key)
        if not item then return end
        local info = item.info
        local take, remaining, delay = next_take(item, class, key .. "|" .. info.clip, release)
        if take then
            local entry = copy(item.spec, extra)
            entry.variation, entry.priority, entry.delay_ms = take, nil, delay or entry.delay_ms
            entry.sfx, entry.vfx = nil, nil
            local played = host.motion.play(actor, entry)
            if played then
                used[info.clip] = { seq = extra.event, take = played.variation, uses = item.uses + 1,
                    takes = info.takes, remaining = remaining }
                history[actor] = used
                return played
            end
        end
    end
end

-- A short run into the first melee blow. The walk already supplies all
-- grid travel. A turn boundary or another action spends the approach.
function M.charge_path(feed, seq, actor, target)
    if not target then return false end
    for i = #feed, 1, -1 do
        local event = feed[i]
        if event.seq < seq then
            local p = event.payload or {}
            local k = event.name
            if k == "turn_start" or k == "turn_end" or k == "round_start"
                or (k == "attack_roll" and p.attacker == actor)
                or (k == "spell_cast" and p.caster == actor)
                or (k == "stand" and p.who == actor) then return false end
            if k == "move" and p.who == actor then
                if not p.from or not p.to or not p.path or #p.path < 2 or p.dragged then return false end
                local function distance(square)
                    return math.max(math.abs(square.col - target.col), math.abs(square.row - target.row))
                end
                local previous = p.path[#p.path - 1]
                return distance(p.to) < distance(previous) and distance(p.from) - distance(p.to) >= 2
            end
        end
    end
    return false
end

-- Older motion packs may not yet have any of the new takes. Only use
-- keys the host actually advertises. Generic charging is for unarmed
-- figures, never a substitute for the correct class's two-hand grip.
local function available(class, kind, move)
    for _, key in ipairs(host.motion.moves(class, kind)) do
        if key == move then
            local info = host.motion.info(class, key)
            if info and (kind ~= "attack" or info.weapon_class == class) then return true end
        end
    end
    return false
end

-- The attacker's take count must not cap the defender's choices. Use a
-- stable event-derived index so replays need no random draws. Occasionally
-- favour evasions even in melee, then rotate the compatible moves.
local choreography = require("data.choreography")

function M.defence_choices(seq, blow, class, ranged, defender_view, action_kind)
    return choreography.resolve_defence(seq, action_kind, blow, defender_view, class, ranged)
end

local HANDLERS = {}

-- An attack: the attacker's blow, and on a miss the target's answer, begun so that its evasion
-- peaks as the blow lands. A spell's attack was shown by its cast.
function HANDLERS.attack_roll(seq, payload, blows, history)
    blows._spell_area = false
    if not payload.attacker then return end
    if payload.spell then
        -- A spell's cast already animates the caster; on a missed spell attack, still have the
        -- defender dodge or block so no miss leaves the target frozen.
        local defender = payload.target and view_of(payload.target)
        if payload.hit == false and defender and standing(payload.target)
            and uses_humanoid_rig(defender) then
            local class_held = host.motion.weapon_class(payload.target)
            local responses = M.defence_choices(seq, nil, class_held, true, defender, "spell")
            varied(history, payload.target, class_held, responses,
                { event = seq, target = payload.attacker }, nil)
        end
        return
    end
    local choices = M.CHOICES.attack
    -- The weapon the attack is made with, from the attacker's own attack entry; a natural attack
    -- (a bite, a fist) names no weapon, so its id finds no class and the blow is unarmed.
    local attacker = view_of(payload.attacker)
    if not uses_humanoid_rig(attacker) then return end
    local entry = require("rules.stats").attack(attacker.stats, payload.attack)
    local weapon = entry and entry.weapon or payload.attack
    local class = host.motion.weapon_class(payload.attacker, weapon)
    local list = (payload.thrown and choices.thrown) or (payload.ranged and choices.ranged)
        or (class == nil and choices.unarmed) or (class == "thrown" and choices.close)
        or (payload.heavy and choices.heavy)
        or (weapon == "scimitar" and choices.scimitar) or choices.melee
    local extra = { event = seq, target = payload.target, weapon = weapon }
    local blow
    if not payload.thrown and not payload.ranged and payload.target then
        local defender = view_of(payload.target)
        if defender and M.charge_path(ecs.get_resource("battle.feed") or {}, seq, payload.attacker, defender.pos)
            and available(class, "attack", "charge") then
            blow = varied(history, payload.attacker, class, { { move = "charge" } }, extra)
        end
    end
    if not blow then
        if list == choices.melee or list == choices.scimitar or list == choices.heavy then
            list = copy(list)
            list[#list + 1] = { move = "strike", direction = "up" }
            if class == "polearm" then list[#list + 1] = { move = "sweep_low" } end
        end
        blow = varied(history, payload.attacker, class, list, extra)
    end
    if not blow or not payload.target then return end
    blows[payload.target] = blow.move
    if payload.hit ~= false or not standing(payload.target) then return end
    local defender = view_of(payload.target)
    if not uses_humanoid_rig(defender) then return end
    local class_held = host.motion.weapon_class(payload.target)
    local action_kind = payload.ranged and "ranged" or "melee"
    local responses = M.defence_choices(seq, blow, class_held, payload.ranged, defender, action_kind)
    varied(history, payload.target, class_held, responses,
        { event = seq, target = payload.attacker }, blow.release_ms)
end

-- Grapple and Shove (unarmed contest): attacker lunges in and defender either dodges/blocks on a
-- failed attempt or recoils/staggers on a landed grapple or push.
local function unarmed_contest(seq, payload, history, action_kind)
    if not payload.who or not payload.target then return end
    local attacker = view_of(payload.who)
    if not uses_humanoid_rig(attacker) then return end
    local class = host.motion.weapon_class(payload.who)
    local extra = { event = seq, target = payload.target }
    local blow
    if action_kind == "shove" then
        local shove_moves = { { move = "shove" }, { move = "shield_bash" }, { move = "kick" } }
        blow = varied(history, payload.who, class, shove_moves, extra)
            or varied(history, payload.who, nil, shove_moves, extra)
    end
    blow = blow
        or varied(history, payload.who, nil, M.CHOICES.attack.unarmed, extra)
        or varied(history, payload.who, class, M.CHOICES.attack.melee, extra)
    local defender = view_of(payload.target)
    if not standing(payload.target) or not uses_humanoid_rig(defender) then return end
    local class_held = host.motion.weapon_class(payload.target)
    if payload.success == false then
        local responses = M.defence_choices(seq, blow, class_held, false, defender, action_kind)
        local extra_def = { event = seq, target = payload.who }
        local answered = varied(history, payload.target, class_held, responses,
            extra_def, blow and blow.release_ms)
        if not answered then
            local fallback = { { move = "sidestep" }, { move = "backstep" },
                { move = "shield_block" }, { move = "brace" }, { move = "parry" } }
            answered = varied(history, payload.target, nil, fallback,
                extra_def, blow and blow.release_ms)
                or varied(history, payload.target, nil, fallback, extra_def, nil)
        end
    else
        -- Reaction clips have no release marker; pass nil release so next_take never drops them,
        -- and align onset to the attacker's shove contact via extra_hit.delay_ms.
        local extra_hit = { event = seq, target = payload.who,
            delay_ms = blow and blow.release_ms or nil }
        local pushed_heavy = { { move = "stagger", direction = "front" } }
        local pushed_light = { { move = "flinch", direction = "front" } }
        if not (varied(history, payload.target, class_held, pushed_heavy, extra_hit, nil)
            or varied(history, payload.target, nil, pushed_heavy, extra_hit, nil)
            or varied(history, payload.target, class_held, pushed_light, extra_hit, nil))
        then
            varied(history, payload.target, nil, pushed_light, extra_hit, nil)
        end
    end
end

function HANDLERS.grapple(seq, payload, _, history)
    unarmed_contest(seq, payload, history, "grapple")
end

function HANDLERS.shove(seq, payload, _, history)
    unarmed_contest(seq, payload, history, "shove")
end

function HANDLERS.dodge(seq, payload, _, history)
    local who = payload.who or payload.actor
    if not who or not standing(who) then return end
    if not uses_humanoid_rig(view_of(who)) then return end
    local cls = host.motion.weapon_class(who)
    local guard = { { move = "dodge_guard" }, { move = "brace" } }
    if not varied(history, who, cls, guard, { event = seq }, nil) then
        varied(history, who, nil, guard, { event = seq }, nil)
    end
end

function HANDLERS.disengage(seq, payload, _, history)
    local who = payload.who or payload.actor
    if not who or not standing(who) then return end
    if not uses_humanoid_rig(view_of(who)) then return end
    local cls = host.motion.weapon_class(who)
    local step = { { move = "backstep" }, { move = "sidestep" } }
    if not varied(history, who, cls, step, { event = seq }, nil) then
        varied(history, who, nil, step, { event = seq }, nil)
    end
end

function HANDLERS.stone_endurance(_, payload, blows)
    if (payload.reduced or 0) > 0 and payload.who then
        blows._reduced = blows._reduced or {}
        blows._reduced[payload.who] = true
    end
end

-- Damage: a flinch or a stagger from the side the blow came from, or the fall at 0 hit points.
function HANDLERS.damage(seq, payload, blows, history)
    if not payload.target then return end
    local function aoe_delay(target_view)
        if not blows._spell_area or not target_view or not target_view.pos then return nil end
        local cx, cy = blows._blast_col, blows._blast_row
        if not cx or not cy then return nil end
        local dc = (target_view.pos.col or 0) - cx
        local dr = (target_view.pos.row or 0) - cy
        local dist = math.sqrt(dc * dc + dr * dr)
        local rel = math.max(0, dist - (blows._blast_min_dist or 0))
        return math.min(math.floor(rel * 45), 180)
    end
    if (payload.total or 0) <= 0 then
        -- When a reaction (e.g. Stone's Endurance) absorbs an incoming blow down to 0, still cue a
        -- crisp brace/block so the defender visibly answers the blast instead of hitting fallback.
        local absorbed = (payload.reduced or 0) > 0
            or (blows._reduced and blows._reduced[payload.target])
        if absorbed and blows._reduced then blows._reduced[payload.target] = nil end
        if absorbed and standing(payload.target) then
            local tv = view_of(payload.target)
            if uses_humanoid_rig(tv) then
                local cls = host.motion.weapon_class(payload.target)
                local shield_first = { { move = "shield_block" } }
                local brace_only = { { move = "brace" } }
                local parry_only = { { move = "parry" } }
                local fallback = { { move = "flinch", direction = "front" } }
                local extra_brace = { event = seq, target = payload.source, delay_ms = aoe_delay(tv) }
                local has_shield = tv.stats and tv.stats.shield
                local cued = (has_shield
                        and (varied(history, payload.target, "shield", shield_first, extra_brace, nil)
                            or varied(history, payload.target, cls, shield_first, extra_brace, nil)))
                    or varied(history, payload.target, cls, brace_only, extra_brace, nil)
                    or varied(history, payload.target, nil, brace_only, extra_brace, nil)
                    or varied(history, payload.target, cls, parry_only, extra_brace, nil)
                    or varied(history, payload.target, nil, parry_only, extra_brace, nil)
                if not cued then
                    if not varied(history, payload.target, cls, fallback, extra_brace, nil) then
                        varied(history, payload.target, nil, fallback, extra_brace, nil)
                    end
                end
            end
        end
        return
    end
    if not uses_humanoid_rig(view_of(payload.target)) then return end
    local class = host.motion.weapon_class(payload.target)
    local before, after = payload.hp_before or 0, payload.hp_after or 0
    if after <= 0 then
        if before <= 0 then return end
        local target_view = view_of(payload.target)
        local drops = choreography.resolve_drop(seq, payload, blows[payload.target], target_view)
        local extra = { event = seq, target = payload.source, delay_ms = aoe_delay(target_view) }
        varied(history, payload.target, class, drops, extra)
        return
    end
    local target_view = view_of(payload.target)
    if target_view and target_view.conditions
        and (target_view.conditions.paralyzed or target_view.conditions.petrified
            or target_view.conditions.stunned)
    then
        -- Keep rigid immobilizing condition holds intact across non-lethal hits so the
        -- defender never snaps back into an active combat crouch.
        return
    end
    local hit = M.CHOICES.hit
    local share = payload.total / math.max(1, payload.max or payload.total)
    local family = (payload.critical or share >= hit.stagger_share) and hit.heavy or hit.light
    local side = M.CHOICES.side[blows[payload.target] or ""]
    if not side and target_view and target_view.pos then
        local ox, oy
        if blows._spell_area and blows._blast_col and blows._blast_row then
            ox, oy = blows._blast_col, blows._blast_row
        elseif payload.source then
            local src = view_of(payload.source)
            if src and src.pos then ox, oy = src.pos.col, src.pos.row end
        end
        if ox and oy then
            local dx = ox - (target_view.pos.col or 0)
            local dy = oy - (target_view.pos.row or 0)
            -- Use target-relative facing when available; head-on blows stay deterministically front.
            local fx, fy = 1, 0
            if target_view.facing then
                fx = math.cos(target_view.facing)
                fy = math.sin(target_view.facing)
            elseif target_view.info and target_view.info.side == "enemies" then
                fx, fy = -1, 0
            end
            local cross = fx * dy - fy * dx
            local dot = fx * dx + fy * dy
            if math.abs(cross) > math.abs(dot) * 0.85 then
                side = cross > 0 and "right" or "left"
            elseif dot < -0.25 then
                side = "back"
            else
                side = "front"
            end
        end
    end
    side = side or "front"
    local extra = { event = seq, target = payload.source, delay_ms = aoe_delay(target_view) }
    local choices = { { move = family, direction = side } }
    if not varied(history, payload.target, class, choices, extra) and side ~= "front" then
        varied(history, payload.target, class, { { move = family, direction = "front" } }, extra)
    end
end

-- Whether spell data `spell` is one `rule` is for.
local function rule_fits(rule, spell)
    for _, field in ipairs(rule.when or {}) do
        if not spell[field] then return false end
    end
    if rule.range ~= nil and spell.range ~= rule.range then return false end
    if rule.area ~= nil and (type(spell.area) ~= "table" or spell.area.shape ~= rule.area) then
        return false
    end
    return true
end

-- A cast: a move picked by the spell's own data.
function HANDLERS.spell_cast(seq, payload, blows, history)
    blows._spell_area = false
    if not payload.caster or not payload.spell then return end
    if not uses_humanoid_rig(view_of(payload.caster)) then return end
    local spell = require("data.spells")[payload.spell]
    if type(spell) ~= "table" then return end
    blows._spell_area = spell.area ~= nil
    if spell.area ~= nil then
        local cx, cy = nil, nil
        if spell.range == "self" then
            local cv = view_of(payload.caster)
            if cv and cv.pos then cx, cy = cv.pos.col, cv.pos.row end
        elseif type(payload.point) == "table" and payload.point.col and payload.point.row then
            cx, cy = payload.point.col, payload.point.row
        elseif type(payload.center) == "table" and payload.center.col and payload.center.row then
            cx, cy = payload.center.col, payload.center.row
        elseif type(payload.targets) == "table" and #payload.targets > 0 then
            local sx, sy, cnt = 0, 0, 0
            for _, tid in ipairs(payload.targets) do
                local tv = view_of(tid)
                if tv and tv.pos then
                    sx, sy, cnt = sx + (tv.pos.col or 0), sy + (tv.pos.row or 0), cnt + 1
                end
            end
            if cnt > 0 then cx, cy = sx / cnt, sy / cnt end
        end
        blows._blast_col, blows._blast_row = cx, cy
        if cx and cy and type(payload.targets) == "table" then
            local min_d = math.huge
            for _, tid in ipairs(payload.targets) do
                local tv = view_of(tid)
                if tv and tv.pos then
                    local d = math.sqrt(((tv.pos.col or 0) - cx)^2 + ((tv.pos.row or 0) - cy)^2)
                    if d < min_d then min_d = d end
                end
            end
            blows._blast_min_dist = min_d < math.huge and min_d or 0
        else
            blows._blast_min_dist = 0
        end
    end
    local class = host.motion.weapon_class(payload.caster)
    local target = type(payload.targets) == "table" and payload.targets[1] or nil
    if target == payload.caster then target = nil end
    local extra = { event = seq, target = target }
    for _, rule in ipairs(M.CHOICES.spells) do
        if rule_fits(rule, spell) then
            local list = rule.moves
            if rule.chant then
                list = {
                    { move = "spell_prayer_open" }, { move = "spell_whisper_release" },
                    { move = "spell_long_channel" },
                }
                if available(class, "spell", "spell_chant") then
                    if varied(history, payload.caster, class, { { move = "spell_chant" } }, extra) then return end
                end
            elseif rule.query then
                list = {}
                for _, key in ipairs(host.motion.spells(class, rule.query)) do
                    list[#list + 1] = { move = key }
                end
            end
            if #list > 0 and varied(history, payload.caster, class, list, extra) then return end
        end
    end
end

-- Standing up from Prone.
function HANDLERS.stand(seq, payload, _, history)
    if payload.who and uses_humanoid_rig(view_of(payload.who)) then
        varied(history, payload.who, host.motion.weapon_class(payload.who),
            M.CHOICES.stand, { event = seq })
    end
end

-- Data-driven condition pose/reaction choreography (`data/choreography.lua` owns the table).
function HANDLERS.condition_added(seq, payload, _, history)
    local who = payload.who or payload.target
    local cond = payload.condition
    if not who or not cond then return end
    if cond == "dodging" then
        if standing(who) and uses_humanoid_rig(view_of(who)) then
            local cls = host.motion.weapon_class(who)
            local guard = { { move = "dodge_guard" }, { move = "brace" } }
            if not varied(history, who, cls, guard, { event = seq }, nil) then
                varied(history, who, nil, guard, { event = seq }, nil)
            end
        end
        return
    end
    local drops = choreography.resolve_condition_drop(seq, cond)
    if #drops == 0 then return end
    local target = view_of(who)
    if not target or not uses_humanoid_rig(target) then return end
    -- Skip if already downed at 0 HP or dead (HANDLERS.damage already cued the drop);
    -- avoids playing a second knockdown clip when `prone` arrives alongside a 0-HP down.
    if (target.health and (target.health.hp or 0) <= 0)
        or (target.conditions and target.conditions.dead)
    then
        return
    end
    local src = payload.source and view_of(payload.source) and payload.source or nil
    varied(history, who, host.motion.weapon_class(who), drops, { event = seq, target = src })
end

-- Release looping condition holds (paralyzed/stunned/petrified/restrained) when cleared,
-- preserving the hold if the combatant is dead/down or still carries another immobilizing condition.
local LOOPING_CONDITIONS = { "paralyzed", "stunned", "petrified", "restrained" }

function HANDLERS.condition_removed(seq, payload)
    local who = payload.who or payload.target
    local cond = payload.condition
    if not who or not cond then return end
    local drops = choreography.resolve_condition_drop(seq, cond)
    if #drops == 0 or not drops[1].loop then return end
    local target = view_of(who)
    if not target or not uses_humanoid_rig(target) then return end
    if (target.health and (target.health.hp or 0) <= 0)
        or (target.conditions and target.conditions.dead)
    then
        return
    end
    if target.conditions then
        for _, other in ipairs(LOOPING_CONDITIONS) do
            if other ~= cond and target.conditions[other] then
                return
            end
        end
    end
    host.motion.stop(who, { event = seq })
end

-- The battle's end: the winners still on their feet cheer. The cues ride the newest feed event.
local function victory(winner)
    local state = require("rules.state")
    -- Let the next survivor answer the first cheer, with a bounded delay for crowds.
    local cheer = host.motion.info(nil, "victory")
    local count = cheer and cheer.takes or 1
    local size = math.max(1, count - (count > 2 and 1 or 0))
    local survivor, previous = 0, nil
    for _, view in ipairs(state.all(state.new_ctx())) do
        if view.info.side == winner and not view.info.token and standing(view.id) then
            -- Skip the stiff arms-out take at index 2, including when new cheers arrive.
            local take = draw(salt(view.id, "victory", { event = survivor }), size) - 1
            if take == previous then take = (take + 1) % size end
            previous = take
            if take >= 2 then take = take + 1 end
            local extra = { delay_ms = math.min(survivor * 890, 1780), variation = take }
            for _, spec in ipairs(M.CHOICES.victory) do
                if host.motion.play(view.id, copy(spec, extra)) then break end
            end
            survivor = survivor + 1
        end
    end
end

--- Cues the motions of every feed event added since the last call, and the winners' cheer once
--- the battle has ended. Called by `turns.tick` after each tick.
function M.tick(review)
    local feed = ecs.get_resource("battle.feed") or {}
    local mark = ecs.get_resource(BOOKMARK) or { seq = 0, cheered = false }
    local newest = feed[#feed] and feed[#feed].seq or 0
    -- A reset counts events from 1 again.
    if newest < mark.seq then mark = { seq = 0, cheered = false } end
    if review then
        -- Open on the left so an action that emitted nothing has an empty interval.
        review.after_seq, review.through_seq = review.after_seq or mark.seq, newest
        host.log("action_span", review)
    end
    local battle = ecs.get_resource("battle.state")
    local ended = battle ~= nil and battle.phase == "ended"
    -- The bookmark moves first: an event is cued once, even when a cue after it fails.
    if newest ~= mark.seq or ended ~= mark.cheered then
        ecs.set_resource(BOOKMARK, { seq = newest, cheered = ended, history = mark.history })
    end
    local history = mark.history or {}
    local blows = {}
    -- The handlers add cues to the feed's events, never events: the list read above stands.
    for _, event in ipairs(feed) do
        -- Some rules events are deliberately omitted from the TV feed. Preserve
        -- their positions so a genuinely lost event remains distinguishable.
        if event.seq > mark.seq then
            host.log("rule_event", { seq = event.seq, kind = event.name })
        end
        local handler = HANDLERS[event.name]
        if event.seq > mark.seq and handler then
            local ok, err = pcall(handler, event.seq, event.payload or {}, blows, history)
            if not ok then
                host.log("motion_error", { seq = event.seq, kind = event.name, error = tostring(err) })
            end
        end
    end
    if newest ~= mark.seq and next(history) then
        ecs.set_resource(BOOKMARK, { seq = newest, cheered = ended, history = history })
    end
    if ended and not mark.cheered and (battle.winner == "heroes" or battle.winner == "enemies") then
        victory(battle.winner)
    end
end

return M
