local turns = require("turns")
local encounter = require("encounter")
local T = {}

t.grid{ cols = 16, rows = 16, no_floor = { { 5, 7 }, { 10, 9 }, { 3, 4 }, { 12, 12 }, { 11, 6 } } }

local function warband()
    ecs.set_resource("battle.config", { preset = "warband" })
    return encounter.rebuild()
end

function T.two_warbands_deploy_in_separate_ranks_around_obstacles()
    local battle = warband()
    local grid = require("rules.grid")
    local monsters = require("data.monsters")
    local occupied, names, kinds = {}, {}, {}
    for side, entries in ipairs({ battle.heroes, battle.monsters }) do
        t.eq(#entries, 10)
        for _, entry in ipairs(entries) do
            local width = 1
            if entry.kind then
                t.ok(not kinds[entry.kind])
                kinds[entry.kind] = true
                width = grid.width(monsters[entry.kind].size)
            end
            for _, square in ipairs(grid.cells(entry.col, entry.row, width)) do
                local cell = grid.key(square.col, square.row)
                t.ok(host.grid.open(square.col, square.row) and not occupied[cell])
                occupied[cell] = true
            end
            t.ok(not names[entry.name])
            t.eq(entry.col < 8, side == 1)
            t.ok(entry.col >= 2 and entry.col <= 13, "hold the rear rank inside the scan")
            t.ok(entry.row >= 4 and entry.row <= 12, "keep both wings in the clearing")
            names[entry.name] = true
        end
    end
    t.ok(kinds.ogre and kinds.skeleton and kinds.zombie)
end

function T.first_round_mixes_spells_bow_shots_and_melee_advances()
    local battle = warband()
    local side, bows, moved, spells = {}, {}, {}, {}
    for i, team in ipairs({ battle.heroes, battle.monsters }) do
        for _, entry in ipairs(team) do side[entry.id] = i end
    end
    turns.start(battle)
    local seen, distinct, charge = 0, 0, false
    local splash, spent_slot, status = false, false, false
    for _ = 1, 200 do
        turns.tick()
        for _, e in ipairs(ecs.get_resource("battle.feed") or {}) do
            if e.seq > seen then
                seen = e.seq
                local p = e.payload
                if e.name == "move" then moved[p.who] = true end
                if e.name == "attack_roll" then
                    if p.attack == "longbow" or p.attack == "shortbow" then bows[side[p.attacker]] = true end
                    if p.mode == "melee" and moved[p.attacker] then charge = true end
                end
                if e.name == "spell_cast" and p.area and #p.targets > 1 then
                    for _, id in ipairs(p.targets) do
                        t.ok(side[id] ~= side[p.caster] and p.covers[id], "only safe area targets with cover")
                    end
                    splash = true
                end
                if e.name == "spell_cast" and p.slots_left and side[p.caster] == 1 then spent_slot = true end
                if e.name == "condition_added" and (p.condition == "paralyzed" or p.condition == "chilled"
                    or p.condition == "slowed" or p.condition == "prone") then status = true end
                if e.name == "spell_cast" and not spells[p.spell] then
                    spells[p.spell], distinct = p.caster, distinct + 1
                end
            end
        end
        if ecs.get_resource("battle.turn").round > 1 then break end
    end
    t.eq(ecs.get_resource("battle.turn").round, 2)
    t.ok(bows[1] and bows[2], "both sides shoot bows")
    t.ok(charge, "at least one combatant closes for a melee strike")
    t.ok(distinct >= 5, "at least five different spells")
    t.ok(splash, "an area spell reports multiple actual victims")
    t.ok(status, "the fight applies a control condition")
    t.ok(spent_slot, "a hero spends a spell slot")
    t.eq(spells.lightning_bolt, "zombie_9", "the undead caster can use lightning")
end

return T
