-- Combat spells of the Cleric and Wizard lists, levels 0 to 3 (SRD 5.2.1 "Spells", pp. 107-169).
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

return {
    -- Cantrips
    fire_bolt = { name = "Fire Bolt", level = 0, school = "evocation", page = 131, cast = "action",
        range = 120, attack = "ranged", damage = { { dice = { 1, 10 }, type = "fire" } }, cantrip_dice = true },
    ray_of_frost = { name = "Ray of Frost", level = 0, school = "evocation", page = 157, cast = "action",
        range = 60, attack = "ranged", damage = { { dice = { 1, 8 }, type = "cold" } }, cantrip_dice = true,
        on_hit = { { kind = "speed_penalty", ft = 10, ends = "start_of_caster_next_turn" } } },
    guidance = { name = "Guidance", level = 0, school = "divination", page = 138, cast = "action", range = "touch",
        allies = true, concentration = true, duration_rounds = 10, effect = "guidance", skill_choice = true,
        check_bonus = { 1, 4 } },
    poison_spray = { name = "Poison Spray", level = 0, school = "necromancy", page = 153, cast = "action",
        range = 30, attack = "ranged", damage = { { dice = { 1, 12 }, type = "poison" } }, cantrip_dice = true },
    resistance = { name = "Resistance", level = 0, school = "abjuration", page = 158, cast = "action",
        range = "touch", allies = true, concentration = true, duration_rounds = 10, effect = "resisting",
        reduce = { 1, 4 }, damage_types = { "acid", "bludgeoning", "cold", "fire", "lightning", "necrotic",
            "piercing", "poison", "radiant", "slashing", "thunder" } },
    sacred_flame = { name = "Sacred Flame", level = 0, school = "evocation", page = 159, cast = "action",
        range = 60, save = { ability = "dex", half = false, ignore_cover = true },
        damage = { { dice = { 1, 8 }, type = "radiant" } }, cantrip_dice = true },
    shillelagh = { name = "Shillelagh", level = 0, school = "transmutation", page = 162, cast = "bonus_action",
        range = "self", self_effect = true, effect = "shillelagh", duration_rounds = 10,
        weapons = { "club", "quarterstaff" },
        weapon_dice = { { 1, 1, 8 }, { 5, 1, 10 }, { 11, 1, 12 }, { 17, 2, 6 } } },
    spare_the_dying = { name = "Spare the Dying", level = 0, school = "necromancy", page = 163, cast = "action",
        range = 15, range_doubles = true, any_creature = true, stabilize = true },

    -- Level 1
    animal_friendship = { name = "Animal Friendship", level = 1, school = "enchantment", page = 107,
        cast = "action", range = 30, creature_types = { "beast" }, save = { ability = "wis" },
        duration_rounds = 14400, on_fail = { { kind = "condition", condition = "charmed",
            ends_on_damage_by = "caster_side", duration = true } },
        upcast = { targets = 1 } },
    bane = { name = "Bane", level = 1, school = "enchantment", page = 112, cast = "action", range = 30,
        targets = 3, save = { ability = "cha" }, concentration = true, duration_rounds = 10,
        on_fail = { { kind = "condition", condition = "baned" } }, penalty = { 1, 4 }, upcast = { targets = 1 } },
    bless = { name = "Bless", level = 1, school = "enchantment", page = 113, cast = "action", range = 30,
        targets = 3, allies = true, concentration = true, duration_rounds = 10, effect = "blessed",
        upcast = { targets = 1 } },
    burning_hands = { name = "Burning Hands", level = 1, school = "evocation", page = 114, cast = "action",
        range = "self", area = { shape = "cone", size = 15 }, save = { ability = "dex", half = true },
        damage = { { dice = { 3, 6 }, type = "fire" } }, upcast = { dice = 1 } },
    command = { name = "Command", level = 1, school = "enchantment", page = 116, cast = "action", range = 60,
        save = { ability = "wis" }, command_words = { "approach", "drop", "flee", "grovel", "halt" },
        on_fail = { { kind = "command", ends = "end_of_target_next_turn" } }, upcast = { targets = 1 } },
    cure_wounds = { name = "Cure Wounds", level = 1, school = "abjuration", page = 121, cast = "action",
        range = "touch", allies = true, heal = { dice = { 2, 8 }, add_modifier = true }, upcast = { dice = 2 } },
    fog_cloud = { name = "Fog Cloud", level = 1, school = "conjuration", page = 133, cast = "action", range = 120,
        concentration = true, duration_rounds = 600, zone = { radius = 20, heavily_obscured = true },
        effect = "fog_cloud", upcast = { radius = 20 } },
    guiding_bolt = { name = "Guiding Bolt", level = 1, school = "evocation", page = 138, cast = "action",
        range = 120, attack = "ranged", damage = { { dice = { 4, 6 }, type = "radiant" } },
        on_hit = { { kind = "mark", mark = "guided", ends = "end_of_caster_next_turn" } }, upcast = { dice = 1 } },
    healing_word = { name = "Healing Word", level = 1, school = "abjuration", page = 139, cast = "bonus_action",
        range = 60, allies = true, heal = { dice = { 2, 4 }, add_modifier = true }, upcast = { dice = 2 } },
    hunters_mark = { name = "Hunter's Mark", level = 1, school = "divination", page = 141, cast = "bonus_action",
        range = 90, concentration = true, duration_rounds = 600, mark = "hunters_mark",
        mark_damage = { dice = { 1, 6 }, type = "force" } },
    inflict_wounds = { name = "Inflict Wounds", level = 1, school = "necromancy", page = 143, cast = "action",
        range = "touch", save = { ability = "con", half = true }, damage = { { dice = { 2, 10 }, type = "necrotic" } },
        upcast = { dice = 1 } },
    magic_missile = { name = "Magic Missile", level = 1, school = "evocation", page = 146, cast = "action",
        range = 120, darts = 3, damage = { { dice = { 1, 4 }, bonus = 1, type = "force" } }, upcast = { darts = 1 } },
    sanctuary = { name = "Sanctuary", level = 1, school = "abjuration", page = 159, cast = "bonus_action",
        range = 30, any_creature = true, effect = "sanctuary", duration_rounds = 10, ward_save = "wis" },
    shield = { name = "Shield", level = 1, school = "abjuration", page = 161, cast = "reaction",
        trigger = "hit_by_attack", range = "self", effect = "shielded", ac_bonus = 5,
        ends = "start_of_caster_next_turn" },
    shield_of_faith = { name = "Shield of Faith", level = 1, school = "abjuration", page = 162, cast = "bonus_action",
        range = 60, allies = true, concentration = true, duration_rounds = 100, effect = "shield_of_faith", ac_bonus = 2 },
    sleep = { name = "Sleep", level = 1, school = "enchantment", page = 163, cast = "action", range = 60,
        area = { shape = "sphere", size = 5 }, save = { ability = "wis" }, concentration = true, duration_rounds = 10,
        immune_condition = "exhaustion", choose_hostile = true,
        on_fail = { { kind = "condition", condition = "incapacitated", ends = "end_of_target_next_turn",
                      then_save = { condition = "unconscious" }, ends_on_damage = true } } },
    thunderwave = { name = "Thunderwave", level = 1, school = "evocation", page = 169, cast = "action",
        range = "self", area = { shape = "cube", size = 15 }, save = { ability = "con", half = true },
        damage = { { dice = { 2, 8 }, type = "thunder" } }, on_fail = { { kind = "push", ft = 10 } },
        upcast = { dice = 1 } },

    -- Level 2
    aid = { name = "Aid", level = 2, school = "abjuration", page = 107, cast = "action", range = 30, targets = 3,
        allies = true, hp_bonus = 5, upcast = { hp = 5 } },
    hold_person = { name = "Hold Person", level = 2, school = "enchantment", page = 141, cast = "action", range = 60,
        creature_types = { "humanoid" }, save = { ability = "wis" }, concentration = true, duration_rounds = 10,
        on_fail = { { kind = "condition", condition = "paralyzed", repeat_save = "end_of_turn" } },
        upcast = { targets = 1 } },
    misty_step = { name = "Misty Step", level = 2, school = "conjuration", page = 150, cast = "bonus_action",
        range = "self", teleport = 30 },
    scorching_ray = { name = "Scorching Ray", level = 2, school = "evocation", page = 159, cast = "action",
        range = 120, attack = "ranged", rays = 3, damage = { { dice = { 2, 6 }, type = "fire" } }, upcast = { rays = 1 } },
    shatter = { name = "Shatter", level = 2, school = "evocation", page = 161, cast = "action", range = 60,
        area = { shape = "sphere", size = 10 }, save = { ability = "con", half = true },
        damage = { { dice = { 3, 8 }, type = "thunder" } }, upcast = { dice = 1 } },
    spiritual_weapon = { name = "Spiritual Weapon", level = 2, school = "evocation", page = 165, cast = "bonus_action",
        range = 60, concentration = true, duration_rounds = 10, attack = "melee", summon = "spiritual_weapon",
        summon_move = 20, damage = { { dice = { 1, 8 }, type = "force", add_modifier = true } }, upcast = { dice = 1 } },

    -- Level 3
    fireball = { name = "Fireball", level = 3, school = "evocation", page = 131, cast = "action", range = 150,
        area = { shape = "sphere", size = 20 }, save = { ability = "dex", half = true },
        damage = { { dice = { 8, 6 }, type = "fire" } }, upcast = { dice = 1 } },
    lightning_bolt = { name = "Lightning Bolt", level = 3, school = "evocation", page = 144, cast = "action",
        range = "self", area = { shape = "line", size = 100 }, save = { ability = "dex", half = true },
        damage = { { dice = { 8, 6 }, type = "lightning" } }, upcast = { dice = 1 } },
    spirit_guardians = { name = "Spirit Guardians", level = 3, school = "conjuration", page = 164, cast = "action",
        range = "self", area = { shape = "emanation", size = 15 }, concentration = true, duration_rounds = 100,
        effect = "spirit_guardians", save = { ability = "wis", half = true },
        damage = { { dice = { 3, 8 }, type = "radiant" } }, upcast = { dice = 1 } },
}
