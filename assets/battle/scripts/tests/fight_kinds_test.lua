-- Fight-level checks: each rules action the tactics should use shows up in the feed of a seeded
-- fight. The feed keeps only the last 64 events, so the harness reads it after every tick.
local tactics = require("tactics")
local turns = require("turns")
local T = {}

local function hero(id, build, level, col, row)
    return { id = id, name = id, class = "fighter", build = build, level = level, col = col, row = row }
end

local function monster(id, kind, col, row)
    return { id = id, name = id, kind = kind, col = col, row = row }
end

local function encounter(heroes, monsters)
    return { level_id = "58d333ae", scene_id = "barn", seed = 1, heroes = heroes, monsters = monsters }
end

-- Play the fight tick by tick. `on_tick(events, world_before)` sees each tick's new events.
-- `setup()` runs after the battle begins. Returns every event in order.
local function play(enc, setup, max_ticks, on_tick)
    turns.start(enc)
    if setup then setup() end
    local all, seen = {}, 0
    for _ = 1, max_ticks or 3000 do
        local before = tactics.read_world()
        local phase = turns.tick()
        local fresh = {}
        for _, e in ipairs(ecs.get_resource("battle.feed") or {}) do
            if e.seq > seen then fresh[#fresh + 1] = e; seen = e.seq end
        end
        for _, e in ipairs(fresh) do all[#all + 1] = e end
        if on_tick then on_tick(fresh, before) end
        if phase == "ended" then break end
    end
    return all
end

local function set_health(id, hp)
    for _, entity in ipairs(ecs.query({ "Combatant" })) do
        if ecs.get(entity, "Combatant").id == id then
            local health = ecs.get(entity, "Health")
            health.hp = hp
            ecs.set(entity, "Health", health)
        end
    end
end

local function spend_uses(id, name)
    for _, entity in ipairs(ecs.query({ "Combatant" })) do
        if ecs.get(entity, "Combatant").id == id then
            local res = ecs.get(entity, "Resources")
            res.uses[name].left = 0
            ecs.set(entity, "Resources", res)
        end
    end
end

local function set_position(id, col, row)
    for _, entity in ipairs(ecs.query({ "Combatant" })) do
        if ecs.get(entity, "Combatant").id == id then ecs.set(entity, "Position", { col = col, row = row }) end
    end
end

local function actor_of(e)
    local p = e.payload
    return p.who or p.attacker or p.helper
end

--- The events of each turn of `who`: from its turn_start to its turn_end.
local function turns_of(events, who)
    local out, current = {}, nil
    for _, e in ipairs(events) do
        if e.name == "turn_start" and e.payload.who == who then current = {}; out[#out + 1] = current end
        if current and actor_of(e) == who then current[#current + 1] = e end
        if e.name == "turn_end" and e.payload.who == who then current = nil end
    end
    return out
end

local function count(list, name)
    local n = 0
    for _, e in ipairs(list) do if e.name == name then n = n + 1 end end
    return n
end

local function default_heroes()
    return { hero("fighter", "melee", 3, 1, 9), hero("archer", "longbow", 3, 1, 11) }
end

function T.dash_closes_a_wide_gap()
    local events = play(encounter(default_heroes(), { monster("g1", "goblin", 18, 9) }))
    local dashed = false
    for _, e in ipairs(events) do if e.name == "dash" then dashed = true end end
    t.ok(dashed, "nobody dashed across a 17 square gap")
end

function T.action_surge_gives_two_actions_of_attacks()
    local events = play(encounter({ hero("fighter", "melee", 3, 5, 9) }, { monster("o1", "ogre", 6, 9) }), nil, 400)
    local surged = false
    for _, turn in ipairs(turns_of(events, "fighter")) do
        if count(turn, "action_surge") > 0 then
            surged = true
            t.ok(count(turn, "attack_roll") >= 2, "action surge without a second attack")
        end
    end
    t.ok(surged, "the fighter never used Action Surge")
end

function T.second_wind_when_hurt()
    local events = play(encounter({ hero("fighter", "melee", 3, 5, 9) }, { monster("o1", "ogre", 6, 9) }),
        function() set_health("fighter", 10) end, 400)
    local wound = false
    for _, e in ipairs(events) do
        if e.name == "healed" and e.payload.reason == "second_wind" then wound = true end
    end
    t.ok(wound, "the hurt fighter never used Second Wind")
end

function T.second_wind_is_not_used_at_full_health()
    local events = play(encounter({ hero("fighter", "melee", 3, 5, 9) }, { monster("g1", "goblin", 9, 9) }), nil, 6)
    for _, e in ipairs(events) do
        t.ok(not (e.name == "healed" and e.payload.reason == "second_wind"), "used Second Wind at full health")
    end
end

function T.badly_hurt_fighter_disengages_then_steps_away()
    local events = play(encounter({ hero("fighter", "melee", 3, 5, 9) }, { monster("o1", "ogre", 6, 9) }),
        function() spend_uses("fighter", "second_wind"); set_health("fighter", 5) end, 6)
    local seen_disengage = false
    for _, turn in ipairs(turns_of(events, "fighter")) do
        local order = {}
        for _, e in ipairs(turn) do order[#order + 1] = e.name end
        local names = table.concat(order, ",")
        if names:find("disengage") then
            seen_disengage = true
            t.ok(names:find("disengage,move"), "no move after Disengage: " .. names)
        end
    end
    t.ok(seen_disengage, "the fighter never disengaged")
end

function T.fighter_stabilizes_a_dying_ally()
    local events = play(encounter({ hero("fighter", "melee", 3, 5, 9), hero("archer", "longbow", 3, 6, 9) },
        { monster("g1", "goblin", 19, 0) }),
        function() set_health("archer", 0); set_position("archer", 5, 11) end, 30)
    local first_aid = false
    for _, e in ipairs(events) do
        if e.name == "stabilize" and e.payload.helper == "fighter" then first_aid = true end
    end
    t.ok(first_aid, "the fighter did not help the dying archer")
end

function T.multiattack_owlbear_attacks_twice()
    local events = play(encounter({ hero("fighter", "melee", 3, 5, 9) }, { monster("s1", "owlbear", 6, 9) }), nil, 400)
    local twice = false
    for _, turn in ipairs(turns_of(events, "s1")) do
        if count(turn, "attack_roll") >= 2 then twice = true end
    end
    t.ok(twice, "the owlbear never made its two Multiattack attacks")
end

function T.level_five_fighter_uses_extra_attack()
    local events = play(encounter({ hero("fighter", "melee", 5, 5, 9) }, { monster("o1", "ogre", 6, 9) }), nil, 400)
    local twice = false
    for _, turn in ipairs(turns_of(events, "fighter")) do
        if count(turn, "attack_roll") >= 2 then twice = true end
    end
    t.ok(twice, "the level 5 fighter never attacked twice in a turn")
end

function T.wolf_does_not_walk_away_after_a_bite()
    local bitten, moved_after_bite = {}, {}
    local events = play(encounter({ hero("fighter", "melee", 3, 5, 9), hero("archer", "longbow", 3, 5, 11) },
        { monster("wolf_1", "wolf", 6, 10), monster("wolf_2", "wolf", 6, 9),
          monster("wolf_3", "wolf", 6, 11), monster("wolf_4", "wolf", 6, 8) }), nil, 600, function(fresh, before)
        for _, e in ipairs(fresh) do
            if e.name == "turn_start" then bitten[e.payload.who] = nil end
            if e.name == "attack_roll" and e.payload.attacker:find("wolf") then bitten[e.payload.attacker] = true end
            if e.name == "move" and e.payload.who:find("wolf") and bitten[e.payload.who] then
                local me = before.by_id[e.payload.who]
                for _, other in ipairs(before.list) do
                    if other.side ~= me.side and other.hp > 0
                        and math.max(math.abs(other.col - me.col), math.abs(other.row - me.row)) <= 1 then
                        moved_after_bite[#moved_after_bite + 1] = e.payload.who
                    end
                end
            end
        end
    end)
    local bites = 0
    for _, e in ipairs(events) do
        if e.name == "attack_roll" and e.payload.attacker:find("wolf") then bites = bites + 1 end
    end
    t.ok(bites > 0, "the wolf never attacked")
    t.eq(#moved_after_bite, 0, "the wolf walked away from a living adjacent enemy after biting")
end

-- Wren, the game's dwarf Cleric (a hero sheet), plays a fight beside the default Fighter.
local function wren_party()
    return { sheet = require("tests.wren_sheet"), id = "wren", name = "Wren", col = 2, row = 9 }
end

function T.wren_the_cleric_plays_a_fight()
    local enc = encounter({ wren_party(), hero("fighter", "melee", 3, 1, 9) },
        { monster("g1", "goblin", 9, 9), monster("g2", "goblin", 9, 10) })
    local cleric_seen = false
    local events = play(enc, function()
        for _, entity in ipairs(ecs.query({ "Combatant" })) do
            local c = ecs.get(entity, "Combatant")
            if c.id == "wren" and c.kind == "cleric" then cleric_seen = true end
        end
    end, 800)
    t.ok(cleric_seen, "Wren's sheet did not become a Cleric combatant")
    local acted = 0
    for _, e in ipairs(events) do
        if e.name == "attack_roll" or e.name == "spell_cast" or e.name == "healed" then
            if actor_of(e) == "wren" or e.payload.caster == "wren" then acted = acted + 1 end
        end
    end
    t.ok(acted > 0, "Wren never attacked, cast or healed")
    t.eq(ecs.get_resource("battle.state").phase, "ended")
end

function T.wren_never_steps_out_of_reach_without_disengage_or_back_in()
    local enc = encounter({ wren_party(), hero("fighter", "melee", 3, 1, 9) },
        { monster("g1", "goblin", 3, 9), monster("g2", "goblin", 3, 10), monster("g3", "goblin", 3, 8) })
    local disengaged, left = false, false
    local bad = {}
    play(enc, nil, 600, function(fresh, before)
        local after
        for _, e in ipairs(fresh) do
            if e.name == "turn_start" then disengaged, left = false, false end
            if actor_of(e) == "wren" and e.name == "disengage" then disengaged = true end
            if actor_of(e) == "wren" and e.name == "move" then
                after = after or tactics.read_world()
                if tactics.beside_foe("wren", before) then
                    left = true
                    if not disengaged then bad[#bad + 1] = "left reach without Disengage" end
                elseif left and tactics.beside_foe("wren", after) then
                    bad[#bad + 1] = "walked back into reach"
                end
            end
        end
    end)
    t.eq(#bad, 0, table.concat(bad, "; "))
end

return T
