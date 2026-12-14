-- Exercise the actual offers, choices and resolved casts through a full initiative order.
local turns = require("turns")
local encounter = require("encounter")
local T = {}
t.grid{ cols = 16, rows = 16, no_floor = { { 4, 8 }, { 12, 6 } } }

function T.eight_duelists_cast_distinct_spells_before_round_two()
    ecs.set_resource("battle.config", { preset = "spell_duel" })
    local duel = encounter.rebuild()
    t.eq(#duel.heroes, 4)
    t.eq(#duel.monsters, 4)
    local expected, occupied = {}, {}
    for _, entries in ipairs({ duel.heroes, duel.monsters }) do
        for _, entry in ipairs(entries) do
            local cell = entry.row * 16 + entry.col
            t.ok(host.grid.open(entry.col, entry.row) and not occupied[cell])
            occupied[cell] = true
            expected[entry.id] = entry.duel_spell
        end
    end
    turns.start(duel)
    local seen, spells, casters, count = 0, {}, {}, 0
    for _ = 1, 80 do
        turns.tick()
        for _, e in ipairs(ecs.get_resource("battle.feed") or {}) do
            if e.seq > seen then
                seen = e.seq
                if e.name == "spell_cast" then
                    local actor, spell = e.payload.caster, e.payload.spell
                    t.eq(spell, expected[actor], actor)
                    t.ok(not spells[spell] and not casters[actor], "duplicate cast by " .. actor)
                    spells[spell], casters[actor] = true, true
                    count = count + 1
                end
            end
        end
        if ecs.get_resource("battle.turn").round > 1 then break end
    end
    t.eq(count, 8)
    t.eq(ecs.get_resource("battle.turn").round, 2)
end

return T
