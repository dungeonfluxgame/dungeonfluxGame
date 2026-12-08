-- Tables every class shares (SRD 5.2.1): the Proficiency Bonus by level (p. 23), the spell slots of
-- full casters (Bard, Cleric, Druid, Sorcerer, Wizard tables, pp. 31-79), half casters (Paladin and
-- Ranger, pp. 53, 58) and the Warlock's Pact Magic (p. 71). Slot lists are indexed by spell level.

local M = {}

M.proficiency = { 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 6, 6 }

M.full_caster_slots = {
    { 2 }, { 3 }, { 4, 2 }, { 4, 3 }, { 4, 3, 2 }, { 4, 3, 3 }, { 4, 3, 3, 1 }, { 4, 3, 3, 2 },
    { 4, 3, 3, 3, 1 }, { 4, 3, 3, 3, 2 }, { 4, 3, 3, 3, 2, 1 }, { 4, 3, 3, 3, 2, 1 },
    { 4, 3, 3, 3, 2, 1, 1 }, { 4, 3, 3, 3, 2, 1, 1 }, { 4, 3, 3, 3, 2, 1, 1, 1 }, { 4, 3, 3, 3, 2, 1, 1, 1 },
    { 4, 3, 3, 3, 2, 1, 1, 1, 1 }, { 4, 3, 3, 3, 3, 1, 1, 1, 1 }, { 4, 3, 3, 3, 3, 2, 1, 1, 1 },
    { 4, 3, 3, 3, 3, 2, 2, 1, 1 },
}

M.half_caster_slots = {
    { 2 }, { 2 }, { 3 }, { 3 }, { 4, 2 }, { 4, 2 }, { 4, 3 }, { 4, 3 }, { 4, 3, 2 }, { 4, 3, 2 },
    { 4, 3, 3 }, { 4, 3, 3 }, { 4, 3, 3, 1 }, { 4, 3, 3, 1 }, { 4, 3, 3, 2 }, { 4, 3, 3, 2 },
    { 4, 3, 3, 3, 1 }, { 4, 3, 3, 3, 1 }, { 4, 3, 3, 3, 2 }, { 4, 3, 3, 3, 2 },
}

-- Pact Magic (p. 71): { count, slot level } per Warlock level.
M.pact_slots = {
    { 1, 1 }, { 2, 1 }, { 2, 2 }, { 2, 2 }, { 2, 3 }, { 2, 3 }, { 2, 4 }, { 2, 4 }, { 2, 5 }, { 2, 5 },
    { 3, 5 }, { 3, 5 }, { 3, 5 }, { 3, 5 }, { 3, 5 }, { 3, 5 }, { 4, 5 }, { 4, 5 }, { 4, 5 }, { 4, 5 },
}

-- Levels at which a class takes the Ability Score Improvement feat (or another feat) and the
-- Epic Boon (level 19), for every class but Fighter and Rogue.
M.feat_levels = { 4, 8, 12, 16, 19 }

return M
