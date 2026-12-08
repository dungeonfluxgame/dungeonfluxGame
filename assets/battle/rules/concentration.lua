-- Concentration (SRD 5.2.1 p. 179). The caster carries the "concentrating" status; every effect it
-- keeps up carries `concentration = <caster id>` and ends with it.

local state = require("rules.state")
local conditions = require("rules.conditions")

local M = {}

M.MAX_DC = 30

-- Begin concentrating on `spell`; any earlier Concentration ends first.
function M.start(ctx, caster, spell, duration_rounds)
    if caster.conditions.concentrating then M.stop(ctx, caster, "new_concentration") end
    conditions.add(ctx, caster, "concentrating", {
        source = caster.id, spell = spell, concentration = caster.id,
        ends = { at = "turn_start", of = caster.id, turn = (caster.res.turn_count or 0) + duration_rounds },
    })
end

function M.stop(ctx, caster, reason)
    local entry = caster.conditions.concentrating
    if not entry then return false end
    local spell = entry.instances and entry.instances[1] and entry.instances[1].spell
    conditions.drop_concentration(ctx, caster.id)
    state.emit(ctx, "concentration_ended", { who = caster.id, spell = spell, reason = reason })
    return true
end

-- After damage: CON save, DC 10 or half the damage (round down), whichever is higher, up to 30.
-- Hook concentration (rules/features/HOOKS.md): before the save a feature may set `keep = true`
-- (Relentless Hunter: damage can't break Concentration on Hunter's Mark); there is no save then.
function M.damaged(ctx, caster, damage)
    local dc = math.min(M.MAX_DC, math.max(10, damage // 2))
    local entry = caster.conditions.concentrating
    local spell = entry and entry.instances and entry.instances[1] and entry.instances[1].spell
    local hooked = require("rules.features").run("concentration", ctx, { caster = caster, spell = spell,
        damage = damage, dc = dc, keep = false }, { caster }, { caster })
    if hooked.keep then
        state.emit(ctx, "concentration_kept", { who = caster.id, spell = spell, damage = damage, dc = dc })
        return { who = caster.id, success = true, kept = true, dc = dc }
    end
    local saves = require("rules.saves")
    -- A status with `concentration_disadvantage` (a monster rider) gives the save Disadvantage.
    local result = saves.roll(ctx, caster, "con", dc, { reason = "concentration", damage = damage,
        disadvantage = require("rules.conditions").any_instance(caster, "concentration_disadvantage") })
    if not result.success then M.stop(ctx, caster, "failed_save") end
    return result
end

-- Effects whose caster no longer concentrates (its duration ran out) end too.
function M.sweep(ctx)
    for _, view in ipairs(state.all(ctx)) do
        for _, name in ipairs(conditions.present(view)) do
            local entry = view.conditions[name] or {}
            for _, instance in ipairs(entry.instances or {}) do
                local caster_id = instance.concentration
                if caster_id and name ~= "concentrating" then
                    local caster = state.get(ctx, caster_id)
                    if not caster or not caster.conditions.concentrating then
                        conditions.drop_concentration(ctx, caster_id)
                    end
                end
            end
        end
    end
end

return M
