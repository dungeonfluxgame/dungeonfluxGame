-- Spell effect code, merged by spell id. Each slice file rules/spells/<slice>.lua (the slices of
-- data/spells.lua) returns { [spell_id] = def } and may register statuses with
-- `features.define(<status>, hooks)` when it loads. A slice not written yet is skipped.
--
-- def (artifacts/tmp/battle-splat/requests-F.md R3; rules/spells.lua calls it):
--   target  = "creatures" | "point" | "area" | "self": the core's check of the cast action;
--   count   = function(caster, spell, slot) -> number of target picks (optional; repeats allowed);
--   plan    = function(ctx, caster, spell, slot, action) -> plan or nil, reason (optional, replaces
--             the check named by `target`);
--   resolve = function(ctx, caster, spell, slot, plan): runs after the slot or action is spent,
--             the spell_cast event and the start of Concentration;
--   options = function(ctx, caster, spell, slot) -> list of cast actions (optional).

local SLICES = { "level0", "level1_a_l", "level1_m_z", "level2_a_l", "level2_m_z", "level3_a_l", "level3_m_z",
    "level4", "level5", "level6", "level7", "level8", "level9" }

local defs = {}
for _, slice in ipairs(SLICES) do
    local module = "rules.spells." .. slice
    local ok, found = pcall(require, module)
    if ok then
        for id, def in pairs(found) do
            assert(defs[id] == nil, "spell effect " .. id .. " is defined twice")
            assert(type(def.resolve) == "function", "spell effect " .. id .. " needs resolve")
            defs[id] = def
        end
    elseif not tostring(found):find("module '" .. module .. "' not found", 1, true) then
        error(found, 0)
    end
end
return defs
