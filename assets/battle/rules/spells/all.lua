-- Spell effect code, merged by spell id. Each slice file rules/spells/<slice>.lua (the slices of
-- data/spells.lua) returns { [spell_id] = def } and may register statuses with
-- `features.define(<status>, hooks)` when it loads. A slice not written yet is skipped; one that
-- fails to load is skipped and reported (data/slices.lua).
--
-- def (artifacts/tmp/battle-splat/requests-F.md R3; rules/spells.lua calls it):
--   target  = "creatures" | "point" | "area" | "self": the core's check of the cast action;
--   count   = function(caster, spell, slot) -> number of target picks (optional; repeats allowed);
--   plan    = function(ctx, caster, spell, slot, action) -> plan or nil, reason (optional, replaces
--             the check named by `target`);
--   resolve = function(ctx, caster, spell, slot, plan): runs after the slot or action is spent,
--             the spell_cast event and the start of Concentration;
--   options = function(ctx, caster, spell, slot) -> list of cast actions (optional).

local slices = require("data.slices")

local defs = {}
for _, slice in ipairs(slices.SPELLS) do
    -- not written yet: skipped; fails to load: skipped and reported (data/slices.lua)
    for id, def in pairs(slices.load("rules.spells." .. slice, { optional = true }) or {}) do
        assert(defs[id] == nil, "spell effect " .. id .. " is defined twice")
        assert(type(def.resolve) == "function", "spell effect " .. id .. " needs resolve")
        defs[id] = def
    end
end
return defs
