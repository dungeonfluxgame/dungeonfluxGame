-- SRD 5.2.1 stat blocks of Challenge Rating 1 ("Monsters A-Z" pp. 258-343, "Animals" pp. 344-364).
-- Fields: data/monsters.lua. Trait code: rules/features/monsters/cr_1.lua. Tests: rules/tests/monsters/cr_1_test.lua.
-- Riders and actions the core cannot run yet stay as data and are listed in requests-cr_1.md.
-- Medium or Small stat blocks (Pirate, Spy) are Medium: the size the riders read.

local function abilities(str, dex, con, int, wis, cha)
    return { str = str, dex = dex, con = con, int = int, wis = wis, cha = cha }
end

local function part(count, sides, bonus, damage_type, requires)
    return { dice = { count, sides }, bonus = bonus, type = damage_type, requires = requires }
end

return {
    animated_armor = {
        name = "Animated Armor", page = 259, size = "medium", creature_type = "construct", alignment = "unaligned",
        ac = 18, hp = 33, hit_dice = "6d8+6", speed = 25, initiative = 2,
        abilities = abilities(14, 11, 13, 1, 3, 1),
        saves = abilities(2, 0, 1, -5, -4, -5),
        senses = { blindsight = 60, passive_perception = 6 },
        defenses = { immunities = { "poison", "psychic" },
            condition_immunities = { "charmed", "deafened", "exhaustion", "frightened", "paralyzed", "petrified",
                "poisoned" } },
        cr = "1", xp = 200,
        multiattack = { count = 2, attacks = { "slam" } },
        attacks = {
            { id = "slam", name = "Slam", melee = true, to_hit = 4, reach = 5,
                damage = { part(1, 6, 2, "bludgeoning") } },
        },
    },
    brass_dragon_wyrmling = {
        name = "Brass Dragon Wyrmling", page = 268, size = "medium", creature_type = "dragon", tags = { "metallic" },
        alignment = "chaotic_good",
        ac = 15, hp = 22, hit_dice = "4d8+4", speed = 30, burrow = 15, fly = 60, initiative = 2,
        abilities = abilities(15, 10, 13, 10, 11, 13),
        saves = abilities(2, 2, 1, 0, 2, 1),
        skills = { perception = 4, stealth = 2 },
        senses = { blindsight = 10, darkvision = 60, passive_perception = 14 },
        defenses = { immunities = { "fire" } },
        cr = "1", xp = 200,
        attacks = {
            { id = "rend", name = "Rend", melee = true, to_hit = 4, reach = 5,
                damage = { part(1, 10, 2, "slashing") } },
        },
        actions = {
            { id = "fire_breath", name = "Fire Breath", recharge = "recharge_5_6", save = { ability = "dex", dc = 11 },
                area = { shape = "line", size = 20, origin = "self" },
                damage = { part(4, 6, 0, "fire") }, half = true },
            -- Sleep Breath: Incapacitated until the end of the target's next turn, then the save repeats; a second
            -- failure makes it Unconscious for 1 minute (the Unconscious ends early on damage).
            { id = "sleep_breath", name = "Sleep Breath", save = { ability = "con", dc = 11 },
                area = { shape = "cone", size = 15, origin = "self" },
                riders = { { kind = "condition", condition = "incapacitated", ends = "end_of_target_next_turn" } },
                second_failure = { kind = "condition", condition = "unconscious", minutes = 1, ends_on_damage = true } },
        },
    },
    bugbear_warrior = {
        name = "Bugbear Warrior", page = 272, size = "medium", creature_type = "fey", tags = { "goblinoid" },
        alignment = "chaotic_evil",
        ac = 14, hp = 33, hit_dice = "6d8+6", speed = 30, initiative = 2,
        abilities = abilities(15, 14, 13, 8, 11, 9),
        saves = abilities(2, 2, 1, -1, 0, -1),
        skills = { stealth = 6, survival = 2 },
        senses = { darkvision = 60, passive_perception = 10 },
        cr = "1", xp = 200,
        traits = { abduct = true },
        attacks = {
            { id = "grab", name = "Grab", melee = true, to_hit = 4, reach = 10,
                damage = { part(2, 6, 2, "bludgeoning") },
                riders = { { kind = "condition", condition = "grappled", max_size = "medium", escape_dc = 12 } } },
            -- Advantage on this attack against a creature Grappled by this bugbear: not expressible (requests-cr_1.md).
            { id = "light_hammer", name = "Light Hammer", weapon = "light_hammer", count = 3,
                melee = true, ranged = true,
                to_hit = 4, reach = 10, range = { 20, 60 }, damage = { part(3, 4, 2, "bludgeoning") } },
        },
    },
    copper_dragon_wyrmling = {
        name = "Copper Dragon Wyrmling", page = 275, size = "medium", creature_type = "dragon", tags = { "metallic" },
        alignment = "chaotic_good",
        ac = 16, hp = 22, hit_dice = "4d8+4", speed = 30, climb = 30, fly = 60, initiative = 3,
        abilities = abilities(15, 12, 13, 14, 11, 13),
        saves = abilities(2, 3, 1, 2, 2, 1),
        skills = { perception = 4, stealth = 3 },
        senses = { blindsight = 10, darkvision = 60, passive_perception = 14 },
        defenses = { immunities = { "acid" } },
        cr = "1", xp = 200,
        attacks = {
            { id = "rend", name = "Rend", melee = true, to_hit = 4, reach = 5,
                damage = { part(1, 10, 2, "slashing") } },
        },
        actions = {
            { id = "acid_breath", name = "Acid Breath", recharge = "recharge_5_6", save = { ability = "dex", dc = 11 },
                area = { shape = "line", size = 20, origin = "self" },
                damage = { part(4, 8, 0, "acid") }, half = true },
            -- Slowing Breath: no Reactions, Speed halved, one action or Bonus Action per turn, until the end of the
            -- target's next turn.
            { id = "slowing_breath", name = "Slowing Breath", save = { ability = "con", dc = 11 },
                area = { shape = "cone", size = 15, origin = "self" },
                riders = {
                    { kind = "no_reactions", ends = "end_of_target_next_turn" },
                    { kind = "speed_halved", ends = "end_of_target_next_turn" },
                    { kind = "one_action_or_bonus_action", ends = "end_of_target_next_turn" },
                } },
        },
    },
    death_dog = {
        name = "Death Dog", page = 279, size = "medium", creature_type = "monstrosity", alignment = "neutral_evil",
        ac = 12, hp = 39, hit_dice = "6d8+12", speed = 40, initiative = 2,
        abilities = abilities(15, 14, 14, 3, 13, 6),
        saves = abilities(2, 2, 2, -4, 1, -2),
        skills = { perception = 5, stealth = 4 },
        senses = { darkvision = 120, passive_perception = 15 },
        defenses = {
            condition_immunities = { "blinded", "charmed", "deafened", "frightened", "stunned", "unconscious" } },
        cr = "1", xp = 200,
        multiattack = { count = 2, attacks = { "bite" } },
        attacks = {
            -- The Bite's Constitution save (Poisoned, then a Hit Point maximum that drops each day): a save rider
            -- with repeats is not expressible yet (requests-cr_1.md).
            { id = "bite", name = "Bite", melee = true, to_hit = 4, reach = 5, damage = { part(1, 4, 2, "piercing") } },
        },
    },
    dryad = {
        name = "Dryad", page = 282, size = "medium", creature_type = "fey", alignment = "neutral",
        ac = 16, hp = 22, hit_dice = "5d8", speed = 30, initiative = 1,
        abilities = abilities(10, 12, 11, 14, 15, 18),
        saves = abilities(0, 1, 0, 2, 2, 4),
        skills = { perception = 4, stealth = 5 },
        senses = { darkvision = 60, passive_perception = 14 },
        cr = "1", xp = 200,
        traits = { magic_resistance = true, speak_with_beasts_and_plants = true },
        multiattack = { count = 1, attacks = { "vine_lash", "thorn_burst" } },
        attacks = {
            { id = "vine_lash", name = "Vine Lash", melee = true, to_hit = 6, reach = 10,
                damage = { part(1, 8, 4, "slashing") } },
            { id = "thorn_burst", name = "Thorn Burst", ranged = true, to_hit = 6, range = { 60, 60 },
                damage = { part(1, 6, 4, "piercing") } },
        },
        spellcasting = { ability = "cha", dc = 14, at_will = { "animal_friendship", "charm_monster", "druidcraft" },
            per_day = { { uses = 1, spells = { "entangle" } }, { uses = 1, spells = { "pass_without_trace" } } } },
        actions = {
            { id = "tree_stride", name = "Tree Stride", bonus_action = true },
        },
    },
    ghoul = {
        name = "Ghoul", page = 288, size = "medium", creature_type = "undead", alignment = "chaotic_evil",
        ac = 12, hp = 22, hit_dice = "5d8", speed = 30, initiative = 2,
        abilities = abilities(13, 15, 10, 7, 10, 6),
        saves = abilities(1, 2, 0, -2, 0, -2),
        senses = { darkvision = 60, passive_perception = 10 },
        defenses = { immunities = { "poison" }, condition_immunities = { "charmed", "exhaustion", "poisoned" } },
        cr = "1", xp = 200,
        multiattack = { count = 2, attacks = { "bite" } },
        attacks = {
            { id = "bite", name = "Bite", melee = true, to_hit = 4, reach = 5,
                damage = { part(1, 6, 2, "piercing"), part(1, 6, 0, "necrotic") } },
            -- Claw: a creature that isn't an Undead or elf saves (CON DC 10) or is Paralyzed until the end
            -- of its next turn. `not_species = "elf"` waits on the core (requests-F.md R11).
            { id = "claw", name = "Claw", melee = true, to_hit = 4, reach = 5, damage = { part(1, 4, 2, "slashing") },
              riders = { { kind = "save", ability = "con", dc = 10, not_creature_type = "undead", not_species = "elf",
                  fail = { { kind = "condition", condition = "paralyzed", ends = "end_of_target_next_turn" } } } } },
        },
    },
    goblin_boss = {
        name = "Goblin Boss", page = 290, size = "small", creature_type = "fey", tags = { "goblinoid" },
        alignment = "chaotic_neutral",
        ac = 17, hp = 21, hit_dice = "6d6", speed = 30, initiative = 2,
        abilities = abilities(10, 15, 10, 10, 8, 10),
        saves = abilities(0, 2, 0, 0, -1, 0),
        skills = { stealth = 6 },
        senses = { darkvision = 60, passive_perception = 9 },
        cr = "1", xp = 200,
        multiattack = { count = 2, attacks = { "scimitar", "shortbow" } },
        attacks = {
            { id = "scimitar", name = "Scimitar", weapon = "scimitar", melee = true, to_hit = 4, reach = 5,
                damage = { part(1, 6, 2, "slashing"), part(1, 4, 0, "slashing", "advantage") } },
            { id = "shortbow", name = "Shortbow", weapon = "shortbow", ammunition = "arrow", ranged = true, to_hit = 4,
                range = { 80, 320 }, damage = { part(1, 6, 2, "piercing"), part(1, 4, 0, "piercing", "advantage") } },
        },
        bonus_actions = { nimble_escape = { options = { "disengage", "hide" } } },
        reactions = {
            redirect_attack = { trigger = "attack_roll_against_self", swap_with_ally = true, ally_max_size = "medium",
                ally_range = 5 },
        },
        ammunition = { arrow = 20 },
    },
    harpy = {
        name = "Harpy", page = 297, size = "medium", creature_type = "monstrosity", alignment = "chaotic_evil",
        ac = 11, hp = 38, hit_dice = "7d8+7", speed = 20, fly = 40, initiative = 1,
        abilities = abilities(12, 13, 12, 7, 10, 13),
        saves = abilities(1, 1, 1, -2, 0, 1),
        senses = { passive_perception = 10 },
        cr = "1", xp = 200,
        attacks = {
            { id = "claw", name = "Claw", melee = true, to_hit = 3, reach = 5, damage = { part(2, 4, 1, "slashing") } },
        },
        -- Luring Song's Charmed rider, repeat saves and movement toward the harpy: not expressible yet.
        actions = {
            { id = "luring_song", name = "Luring Song", save = { ability = "wis", dc = 11 },
                area = { shape = "emanation", size = 300, origin = "self" } },
        },
    },
    hippogriff = {
        name = "Hippogriff", page = 298, size = "large", creature_type = "monstrosity", alignment = "unaligned",
        ac = 11, hp = 26, hit_dice = "4d10+4", speed = 40, fly = 60, initiative = 1,
        abilities = abilities(17, 13, 13, 2, 12, 8),
        saves = abilities(3, 1, 1, -4, 1, -1),
        skills = { perception = 5 },
        senses = { passive_perception = 15 },
        cr = "1", xp = 200,
        traits = { flyby = true },
        multiattack = { count = 2, attacks = { "rend" } },
        attacks = {
            { id = "rend", name = "Rend", melee = true, to_hit = 5, reach = 5, damage = { part(1, 8, 3, "slashing") } },
        },
    },
    imp = {
        name = "Imp", page = 300, size = "tiny", creature_type = "fiend", tags = { "devil" }, alignment = "lawful_evil",
        ac = 13, hp = 21, hit_dice = "6d4+6", speed = 20, fly = 40, initiative = 3,
        abilities = abilities(6, 17, 13, 11, 12, 14),
        saves = abilities(-2, 3, 1, 0, 1, 2),
        skills = { deception = 4, insight = 3, stealth = 5 },
        senses = { darkvision = 120, passive_perception = 11 },
        defenses = { resistances = { "cold" }, immunities = { "fire", "poison" },
            condition_immunities = { "poisoned" } },
        cr = "1", xp = 200,
        traits = { magic_resistance = true },
        attacks = {
            { id = "sting", name = "Sting", melee = true, to_hit = 5, reach = 5,
                damage = { part(1, 6, 3, "piercing"), part(2, 6, 0, "poison") } },
        },
        actions = {
            { id = "invisibility", name = "Invisibility", spell = "invisibility", self = true },
            { id = "shape_shift", name = "Shape-Shift", forms = { "rat", "raven", "spider" } },
        },
    },
    pirate = {
        name = "Pirate", page = 314, size = "medium", creature_type = "humanoid", alignment = "neutral",
        ac = 14, hp = 33, hit_dice = "6d8+6", speed = 30, initiative = 5,
        abilities = abilities(10, 16, 12, 8, 12, 14),
        saves = abilities(0, 5, 1, -1, 1, 4),
        senses = { passive_perception = 11 },
        cr = "1", xp = 200,
        multiattack = { count = 2, attacks = { "dagger" }, replace_one = { "enthralling_panache" } },
        attacks = {
            { id = "dagger", name = "Dagger", weapon = "dagger", count = 6, melee = true, ranged = true, to_hit = 5,
                reach = 5, range = { 20, 60 }, damage = { part(1, 4, 3, "piercing") } },
        },
        actions = {
            { id = "enthralling_panache", name = "Enthralling Panache", save = { ability = "wis", dc = 12 }, range = 30,
                riders = { { kind = "condition", condition = "charmed", ends = "end_of_source_next_turn" } } },
        },
    },
    quasit = {
        name = "Quasit", page = 317, size = "tiny", creature_type = "fiend", tags = { "demon" },
        alignment = "chaotic_evil",
        ac = 13, hp = 25, hit_dice = "10d4", speed = 40, initiative = 3,
        abilities = abilities(5, 17, 10, 7, 10, 10),
        saves = abilities(-3, 3, 0, -2, 0, 0),
        skills = { stealth = 5 },
        senses = { darkvision = 120, passive_perception = 10 },
        defenses = { resistances = { "cold", "fire", "lightning" }, immunities = { "poison" },
            condition_immunities = { "poisoned" } },
        cr = "1", xp = 200,
        traits = { magic_resistance = true },
        attacks = {
            { id = "rend", name = "Rend", melee = true, to_hit = 5, reach = 5, damage = { part(1, 4, 3, "slashing") },
                riders = { { kind = "condition", condition = "poisoned", ends = "end_of_source_next_turn" } } },
        },
        actions = {
            { id = "invisibility", name = "Invisibility", spell = "invisibility", self = true },
            -- Frightened; the target repeats the save at the end of each of its turns, and after 1 minute it
            -- succeeds automatically.
            { id = "scare", name = "Scare", per_day = 1, save = { ability = "wis", dc = 10 }, range = 20,
              auto_success_after = { minutes = 1 },
                riders = { { kind = "condition", condition = "frightened", ends = "repeat_save" } } },
            { id = "shape_shift", name = "Shape-Shift", forms = { "bat", "centipede", "toad" } },
        },
    },
    specter = {
        name = "Specter", page = 327, size = "medium", creature_type = "undead", alignment = "chaotic_evil",
        ac = 12, hp = 22, hit_dice = "5d8", speed = 30, fly = 50, hover = true, initiative = 2,
        abilities = abilities(1, 14, 11, 10, 10, 11),
        saves = abilities(-5, 2, 0, 0, 0, 0),
        senses = { darkvision = 60, passive_perception = 10 },
        defenses = {
            resistances = { "acid", "bludgeoning", "cold", "fire", "lightning", "piercing", "slashing", "thunder" },
            immunities = { "necrotic", "poison" },
            condition_immunities = { "charmed", "exhaustion", "grappled", "paralyzed", "petrified", "poisoned", "prone",
                "restrained", "unconscious" },
        },
        cr = "1", xp = 200,
        traits = { incorporeal_movement = true, sunlight_sensitivity = true },
        attacks = {
            { id = "life_drain", name = "Life Drain", melee = true, to_hit = 4, reach = 5,
                damage = { part(2, 6, 0, "necrotic") }, riders = { { kind = "reduce_max_hp" } } },
        },
    },
    sphinx_of_wonder = {
        name = "Sphinx of Wonder", page = 327, size = "tiny", creature_type = "celestial", alignment = "lawful_good",
        ac = 13, hp = 24, hit_dice = "7d4+7", speed = 20, fly = 40, initiative = 3,
        abilities = abilities(6, 17, 13, 15, 12, 11),
        saves = abilities(-2, 3, 1, 2, 1, 0),
        skills = { arcana = 4, religion = 4, stealth = 5 },
        senses = { darkvision = 60, passive_perception = 11 },
        defenses = { resistances = { "necrotic", "psychic", "radiant" } },
        cr = "1", xp = 200,
        -- Burst of Ingenuity (2/Day Reaction) is the trait burst_of_ingenuity (rules/features/monsters/cr_1.lua).
        traits = { magic_resistance = true, burst_of_ingenuity = { uses = 2 } },
        attacks = {
            { id = "rend", name = "Rend", melee = true, to_hit = 5, reach = 5,
                damage = { part(1, 4, 3, "slashing"), part(2, 6, 0, "radiant") } },
        },
    },
    spy = {
        name = "Spy", page = 329, size = "medium", creature_type = "humanoid", alignment = "neutral",
        ac = 12, hp = 27, hit_dice = "6d8", speed = 30, climb = 30, initiative = 4,
        abilities = abilities(10, 15, 10, 12, 14, 16),
        saves = abilities(0, 2, 0, 1, 2, 3),
        skills = { deception = 5, insight = 4, investigation = 5, perception = 6, sleight_of_hand = 4, stealth = 6 },
        senses = { passive_perception = 16 },
        cr = "1", xp = 200,
        attacks = {
            { id = "shortsword", name = "Shortsword", weapon = "shortsword", melee = true, to_hit = 4, reach = 5,
                damage = { part(1, 6, 2, "piercing"), part(2, 6, 0, "poison") } },
            { id = "hand_crossbow", name = "Hand Crossbow", weapon = "hand_crossbow", ammunition = "bolt",
                ranged = true,
                to_hit = 4, range = { 30, 120 }, damage = { part(1, 6, 2, "piercing"), part(2, 6, 0, "poison") } },
        },
        bonus_actions = { cunning_action = { options = { "dash", "disengage", "hide" } } },
        ammunition = { bolt = 20 },
    },
    brown_bear = {
        name = "Brown Bear", page = 346, size = "large", creature_type = "beast", alignment = "unaligned",
        ac = 11, hp = 22, hit_dice = "3d10+6", speed = 40, climb = 30, initiative = 1,
        abilities = abilities(17, 12, 15, 2, 13, 7),
        saves = abilities(3, 1, 2, -4, 1, -2),
        skills = { perception = 3 },
        senses = { darkvision = 60, passive_perception = 13 },
        cr = "1", xp = 200,
        multiattack = { count = 2, attacks = { "bite", "claw" } },
        attacks = {
            { id = "bite", name = "Bite", melee = true, to_hit = 5, reach = 5, damage = { part(1, 8, 3, "piercing") } },
            { id = "claw", name = "Claw", melee = true, to_hit = 5, reach = 5, damage = { part(1, 4, 3, "slashing") },
                riders = { { kind = "condition", condition = "prone", max_size = "large" } } },
        },
    },
    dire_wolf = {
        name = "Dire Wolf", page = 347, size = "large", creature_type = "beast", alignment = "unaligned",
        ac = 14, hp = 22, hit_dice = "3d10+6", speed = 50, initiative = 2,
        abilities = abilities(17, 15, 15, 3, 12, 7),
        saves = abilities(3, 2, 2, -4, 1, -2),
        skills = { perception = 5, stealth = 4 },
        senses = { darkvision = 60, passive_perception = 15 },
        cr = "1", xp = 200,
        traits = { pack_tactics = true },
        attacks = {
            { id = "bite", name = "Bite", melee = true, to_hit = 5, reach = 5, damage = { part(1, 10, 3, "piercing") },
                riders = { { kind = "condition", condition = "prone", max_size = "large" } } },
        },
    },
    giant_eagle = {
        name = "Giant Eagle", page = 350, size = "large", creature_type = "celestial", alignment = "neutral_good",
        ac = 13, hp = 26, hit_dice = "4d10+4", speed = 10, fly = 80, initiative = 3,
        abilities = abilities(16, 17, 13, 8, 14, 10),
        saves = abilities(3, 3, 1, -1, 2, 0),
        skills = { perception = 6 },
        senses = { passive_perception = 16 },
        defenses = { resistances = { "necrotic", "radiant" } },
        cr = "1", xp = 200,
        multiattack = { count = 2, attacks = { "rend" } },
        attacks = {
            { id = "rend", name = "Rend", melee = true, to_hit = 5, reach = 5,
                damage = { part(1, 4, 3, "slashing"), part(1, 6, 0, "radiant") } },
        },
    },
    giant_hyena = {
        name = "Giant Hyena", page = 352, size = "large", creature_type = "beast", alignment = "unaligned",
        ac = 12, hp = 45, hit_dice = "6d10+12", speed = 50, initiative = 2,
        abilities = abilities(16, 14, 14, 2, 12, 7),
        saves = abilities(3, 2, 2, -4, 1, -2),
        skills = { perception = 3 },
        senses = { darkvision = 60, passive_perception = 13 },
        cr = "1", xp = 200,
        attacks = {
            { id = "bite", name = "Bite", melee = true, to_hit = 5, reach = 5, damage = { part(2, 6, 3, "piercing") } },
        },
        actions = {
            { id = "rampage", name = "Rampage", bonus_action = true, per_day = 1, trigger = "target_bloodied",
                move = "half_speed", attack = "bite" },
        },
    },
    giant_octopus = {
        name = "Giant Octopus", page = 352, size = "large", creature_type = "beast", alignment = "unaligned",
        ac = 11, hp = 45, hit_dice = "7d10+7", speed = 10, swim = 60, initiative = 1,
        abilities = abilities(17, 13, 13, 5, 10, 4),
        saves = abilities(3, 1, 1, -3, 0, -3),
        skills = { perception = 4, stealth = 5 },
        senses = { darkvision = 60, passive_perception = 14 },
        cr = "1", xp = 200,
        traits = { water_breathing = true },
        -- Restrained while Grappled by the tentacles: the core's riders cannot depend on the Grappled rider yet
        -- (requests-cr_1.md), so only the Grappled rider is listed.
        attacks = {
            { id = "tentacles", name = "Tentacles", melee = true, to_hit = 5, reach = 10,
                damage = { part(2, 6, 3, "bludgeoning") },
                riders = { { kind = "condition", condition = "grappled", max_size = "medium", escape_dc = 13 } } },
        },
        reactions = {
            ink_cloud = { per_day = 1, trigger = "damage_taken_underwater", underwater = true,
                area = { shape = "cube", size = 10, origin = "self" }, heavily_obscured = true, rounds = 10,
                move = "swim_speed" },
        },
    },
    giant_spider = {
        name = "Giant Spider", page = 353, size = "large", creature_type = "beast", alignment = "unaligned",
        ac = 14, hp = 26, hit_dice = "4d10+4", speed = 30, climb = 30, initiative = 3,
        abilities = abilities(14, 16, 12, 2, 11, 4),
        saves = abilities(2, 3, 1, -4, 0, -3),
        skills = { perception = 4, stealth = 7 },
        senses = { darkvision = 60, passive_perception = 14 },
        cr = "1", xp = 200,
        traits = { spider_climb = true, web_walker = true },
        attacks = {
            { id = "bite", name = "Bite", melee = true, to_hit = 5, reach = 5,
                damage = { part(1, 8, 3, "piercing"), part(2, 6, 0, "poison") } },
        },
        actions = {
            -- The web holds until it is destroyed (AC 10, HP 5): no end is modelled, so Restrained lasts.
            { id = "web", name = "Web", recharge = "recharge_5_6", save = { ability = "dex", dc = 13 }, range = 60,
                riders = { { kind = "condition", condition = "restrained" } } },
        },
    },
    giant_toad = {
        name = "Giant Toad", page = 354, size = "large", creature_type = "beast", alignment = "unaligned",
        ac = 11, hp = 39, hit_dice = "6d10+6", speed = 30, swim = 30, initiative = 1,
        abilities = abilities(15, 13, 13, 2, 10, 3),
        saves = abilities(2, 1, 1, -4, 0, -4),
        senses = { darkvision = 60, passive_perception = 10 },
        cr = "1", xp = 200,
        traits = { amphibious = true, standing_leap = true },
        attacks = {
            { id = "bite", name = "Bite", melee = true, to_hit = 4, reach = 5,
                damage = { part(1, 6, 2, "piercing"), part(2, 4, 0, "poison") },
                riders = { { kind = "condition", condition = "grappled", max_size = "medium", escape_dc = 12 } } },
        },
        -- Swallow: the swallowed Blinded and Restrained target, Total Cover, and acid damage at the end of each
        -- of the toad's turns are not expressible yet (requests-cr_1.md).
        actions = {
            { id = "swallow", name = "Swallow", requires_grappled = true, max_size = "medium" },
        },
    },
    giant_vulture = {
        name = "Giant Vulture", page = 354, size = "large", creature_type = "monstrosity", alignment = "neutral_evil",
        ac = 10, hp = 25, hit_dice = "3d10+9", speed = 10, fly = 60, initiative = 0,
        abilities = abilities(15, 10, 16, 6, 12, 7),
        saves = abilities(2, 0, 3, -2, 1, -2),
        skills = { perception = 3 },
        senses = { darkvision = 60, passive_perception = 13 },
        defenses = { resistances = { "necrotic" } },
        cr = "1", xp = 200,
        traits = { pack_tactics = true },
        attacks = {
            { id = "gouge", name = "Gouge", melee = true, to_hit = 4, reach = 5, damage = { part(2, 6, 2, "piercing") },
                riders = { { kind = "condition", condition = "poisoned", ends = "end_of_target_next_turn" } } },
        },
    },
    lion = {
        name = "Lion", page = 356, size = "large", creature_type = "beast", alignment = "unaligned",
        ac = 12, hp = 22, hit_dice = "4d10", speed = 50, initiative = 2,
        abilities = abilities(17, 15, 11, 3, 12, 8),
        saves = abilities(3, 2, 0, -4, 1, -1),
        skills = { perception = 3, stealth = 4 },
        senses = { darkvision = 60, passive_perception = 13 },
        cr = "1", xp = 200,
        traits = { pack_tactics = true, running_leap = true },
        multiattack = { count = 2, attacks = { "rend" }, replace_one = { "roar" } },
        attacks = {
            { id = "rend", name = "Rend", melee = true, to_hit = 5, reach = 5, damage = { part(1, 8, 3, "slashing") } },
        },
        actions = {
            { id = "roar", name = "Roar", save = { ability = "wis", dc = 11 }, range = 15,
                riders = { { kind = "condition", condition = "frightened", ends = "end_of_source_next_turn" } } },
        },
    },
    swarm_of_piranhas = {
        name = "Swarm of Piranhas", page = 362, size = "medium", creature_type = "beast", tags = { "swarm" },
        alignment = "unaligned",
        ac = 13, hp = 28, hit_dice = "8d8-8", speed = 5, swim = 40, initiative = 3,
        abilities = abilities(13, 16, 9, 1, 7, 2),
        saves = abilities(1, 3, -1, -5, -2, -4),
        senses = { darkvision = 60, passive_perception = 8 },
        defenses = { resistances = { "bludgeoning", "piercing", "slashing" },
            condition_immunities = { "charmed", "frightened", "grappled", "paralyzed", "petrified", "prone",
                "restrained",
                "stunned" } },
        cr = "1", xp = 200,
        traits = { swarm = true, water_breathing = true },
        -- Advantage on the Bites against a target below its Hit Point maximum is not expressible yet
        -- (requests-cr_1.md).
        attacks = {
            { id = "bites", name = "Bites", melee = true, to_hit = 5, reach = 5,
                damage = { part(2, 4, 3, "piercing") }, bloodied = { damage = { part(1, 4, 3, "piercing") } } },
        },
    },
    tiger = {
        name = "Tiger", page = 363, size = "large", creature_type = "beast", alignment = "unaligned",
        ac = 13, hp = 30, hit_dice = "4d10+8", speed = 40, initiative = 3,
        abilities = abilities(17, 16, 14, 3, 12, 8),
        saves = abilities(3, 3, 2, -4, 1, -1),
        skills = { perception = 3, stealth = 7 },
        senses = { darkvision = 60, passive_perception = 13 },
        cr = "1", xp = 200,
        attacks = {
            { id = "rend", name = "Rend", melee = true, to_hit = 5, reach = 5, damage = { part(2, 6, 3, "slashing") },
                riders = { { kind = "condition", condition = "prone", max_size = "large" } } },
        },
        bonus_actions = { nimble_escape = { options = { "disengage", "hide" } } },
    },
}
