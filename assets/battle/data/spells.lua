-- Every SRD 5.2.1 spell with a use in a fight, levels 0 to 9 ("Spell Descriptions", pp. 107-175).
-- The spells live in data/spells/level<N>.lua; this module merges them into one table by id.
-- Ids are the SRD ids of content/srd-5.2.1/spells.json with "_" for "-".
-- Spellcasting rules pp. 102-105: spell attack = ability modifier + Proficiency Bonus; save DC =
-- 8 + ability modifier + Proficiency Bonus; one spell with a spell slot per turn (p. 105).
--
-- Fields (ids and enums only):
--   level, school, page, cast = "action" | "bonus_action" | "reaction"
--   range = feet, or "touch", or "self"
--   attack = "ranged" | "melee"   (a spell attack roll per target or per ray)
--   save = { ability, half = bool, ignore_cover = bool }
--   damage = list of { dice = {count, sides}, bonus, type, add_modifier = bool }
--   heal = { dice = {count, sides}, add_modifier = bool }
--   area = { shape = "sphere" | "cone" | "cube" | "line" | "emanation", size = feet }
--   targets = how many creatures (default 1); rays / darts for multi-hit spells
--   upcast = what one slot level above `level` adds: { dice = n, targets = n, rays = n, darts = n,
--            hp = n }
--   cantrip_dice = true: one more damage die at character levels 5, 11 and 17
--   concentration = true; duration_rounds (1 minute = 10 rounds)
--   on_hit / on_fail = list of effects { kind = "condition", condition, ends, repeat_save } |
--            { kind = "mark", mark = id, ends } | { kind = "speed_penalty", ft, ends } |
--            { kind = "push", ft }
--   effect = a condition id the spell puts on each target for its duration
--   creature_types = which creature types it can target
--   choose_hostile = true: an area that affects only the caster's enemies ("creatures of your choice")
--   immune_condition = creatures immune to this condition succeed on the save automatically
--   any_creature = true: any creature may be the target (not only enemies, or allies with `allies`)
--   range_doubles = true: a cantrip whose range doubles at character levels 5, 11 and 17
--   stabilize = true: the target at 0 Hit Points becomes Stable
--   mark = a status put on one enemy for the duration; mark_damage = extra damage when the caster
--            hits that enemy with an attack roll
--   zone = { radius = feet, heavily_obscured = bool }: a Sphere left on the battlefield
--   command_words = the commands the caster may choose (cast action field `command`)
--   damage_types = the damage types the caster may choose (cast action field `damage_type`)
--   skill_choice = true: the caster chooses a skill (cast action field `skill`)
--   reduce = dice the chosen damage type is reduced by, once per turn; check_bonus = dice added
--   penalty = dice subtracted from the target's attack rolls and saving throws
--   ward_save = the ability of the save a creature makes to target the warded creature
--   self_effect = true: the spell puts `effect` on the caster; weapons = the attacks it changes
--   weapon_dice = { {level, count, sides}, ... } the weapon's damage die by character level
--   ends_on_damage_by = "caster_side": the effect ends when the caster or an ally damages the target
--   duration_rounds without concentration: the effect ends at the start of the caster's turn that
--            many turns later

-- The slices, one file each in data/spells/ (effect code: rules/spells/<slice>.lua; tests:
-- rules/tests/spells/<slice>_test.lua). A level's ids are split by first letter where the level
-- is large.
local SLICES = { "level0", "level1_a_l", "level1_m_z", "level2_a_l", "level2_m_z", "level3_a_l", "level3_m_z",
    "level4", "level5", "level6", "level7", "level8", "level9" }

local spells = {}
for _, slice in ipairs(SLICES) do
    for id, spell in pairs(require("data.spells." .. slice)) do
        assert(spells[id] == nil, "spell " .. id .. " is listed twice")
        assert(slice:sub(6, 6) == tostring(spell.level), "spell " .. id .. " is not in its level's slice")
        spells[id] = spell
    end
end
return spells
