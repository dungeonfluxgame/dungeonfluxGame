-- SRD 5.2.1 stat blocks, as data. Every number below is copied from the stat block on the page
-- named in `page`. Proficiency Bonus comes from the CR (SRD p. 256), never a per-monster number.
--
-- attacks[i]: id, name, weapon (weapon id when the action uses a weapon, for its properties),
--   melee / ranged (both for "Melee or Ranged Attack Roll"), to_hit, reach (ft), range {normal, long},
--   damage = list of parts { dice = {count, sides}, bonus, type, requires = "advantage" },
--   ammunition (piece used per shot) or count (thrown pieces carried, from Gear),
--   save = { ability, dc } for a saving-throw action instead of an attack roll,
--   riders = list of on-hit effects (ids and enums only):
--     { kind = "condition", condition = id, max_size = size, ends = "end_of_target_next_turn" }
--     { kind = "reduce_max_hp" }  (the Wight's Life Drain)
-- multiattack = { count, attacks = {ids}, replace_one = {ids} }
-- traits: pack_tactics, sunlight_sensitivity, undead_fortitude, regeneration, nimble_escape.
-- ammunition: pieces carried for an Ammunition weapon. The Gear lines name the bow but not the
--   arrows; 20 is the encounter default these stat blocks are admitted with (Rust df-rules
--   took the count from the encounter; an encounter may override it with `ammunition`).

local function abilities(str, dex, con, int, wis, cha)
    return { str = str, dex = dex, con = con, int = int, wis = wis, cha = cha }
end

local function part(count, sides, bonus, damage_type, requires)
    return { dice = { count, sides }, bonus = bonus, type = damage_type, requires = requires }
end


return {
    bandit = {
        name = "Bandit", page = 261, size = "medium", creature_type = "humanoid",
        ac = 12, hp = 11, hit_dice = "2d8+2", speed = 30, initiative = 1,
        abilities = abilities(11, 12, 12, 10, 10, 10),
        saves = abilities(0, 1, 1, 0, 0, 0),
        cr = "1/8", xp = 25,
        attacks = {
            { id = "scimitar", name = "Scimitar", weapon = "scimitar", melee = true, to_hit = 3, reach = 5,
              damage = { part(1, 6, 1, "slashing") } },
            { id = "light_crossbow", name = "Light Crossbow", weapon = "light_crossbow", ranged = true, to_hit = 3,
              range = { 80, 320 }, ammunition = "bolt", damage = { part(1, 8, 1, "piercing") } },
        },
        ammunition = { bolt = 20 },
    },
    cultist = {
        name = "Cultist", page = 278, size = "medium", creature_type = "humanoid",
        ac = 12, hp = 9, hit_dice = "2d8", speed = 30, initiative = 1,
        abilities = abilities(11, 12, 10, 10, 11, 10),
        saves = abilities(0, 1, 0, 0, 2, 0),
        skills = { deception = 2, religion = 2 },
        cr = "1/8", xp = 25,
        attacks = {
            { id = "ritual_sickle", name = "Ritual Sickle", weapon = "sickle", melee = true, to_hit = 3, reach = 5,
              damage = { part(1, 4, 1, "slashing"), part(0, 0, 1, "necrotic") } },
        },
    },
    guard = {
        name = "Guard", page = 296, size = "medium", creature_type = "humanoid",
        ac = 16, hp = 11, hit_dice = "2d8+2", speed = 30, initiative = 1,
        abilities = abilities(13, 12, 12, 10, 11, 10),
        saves = abilities(1, 1, 1, 0, 0, 0),
        skills = { perception = 2 },
        cr = "1/8", xp = 25,
        gear = { shield = true },
        attacks = {
            { id = "spear", name = "Spear", weapon = "spear", melee = true, ranged = true, to_hit = 3, reach = 5,
              range = { 20, 60 }, count = 1, damage = { part(1, 6, 1, "piercing") } },
        },
    },
    goblin = {
        name = "Goblin Warrior", page = 290, size = "small", creature_type = "fey",
        ac = 15, hp = 10, hit_dice = "3d6", speed = 30, initiative = 2,
        abilities = abilities(8, 15, 10, 10, 8, 8),
        saves = abilities(-1, 2, 0, 0, -1, -1),
        skills = { stealth = 6 },
        senses = { darkvision = 60 },
        cr = "1/4", xp = 50,
        gear = { shield = true },
        attacks = {
            { id = "scimitar", name = "Scimitar", weapon = "scimitar", melee = true, to_hit = 4, reach = 5,
              damage = { part(1, 6, 2, "slashing"), part(1, 4, 0, "slashing", "advantage") } },
            { id = "shortbow", name = "Shortbow", weapon = "shortbow", ranged = true, to_hit = 4,
              range = { 80, 320 }, ammunition = "arrow",
              damage = { part(1, 6, 2, "piercing"), part(1, 4, 0, "piercing", "advantage") } },
        },
        bonus_actions = { nimble_escape = { options = { "disengage", "hide" } } },
        ammunition = { arrow = 20 },
    },
    kobold = {
        name = "Kobold Warrior", page = 302, size = "small", creature_type = "dragon",
        ac = 14, hp = 7, hit_dice = "3d6-3", speed = 30, initiative = 2,
        abilities = abilities(7, 15, 9, 8, 7, 8),
        saves = abilities(-2, 2, -1, -1, -2, -1),
        senses = { darkvision = 60 },
        cr = "1/8", xp = 25,
        traits = { pack_tactics = true, sunlight_sensitivity = true },
        attacks = {
            { id = "dagger", name = "Dagger", weapon = "dagger", melee = true, ranged = true, to_hit = 4, reach = 5,
              range = { 20, 60 }, count = 3, damage = { part(1, 4, 2, "piercing") } },
        },
    },
    skeleton = {
        name = "Skeleton", page = 325, size = "medium", creature_type = "undead",
        ac = 14, hp = 13, hit_dice = "2d8+4", speed = 30, initiative = 3,
        abilities = abilities(10, 16, 15, 6, 8, 5),
        saves = abilities(0, 3, 2, -2, -1, -3),
        senses = { darkvision = 60 },
        cr = "1/4", xp = 50,
        defenses = { vulnerabilities = { "bludgeoning" }, immunities = { "poison" },
                     condition_immunities = { "exhaustion", "poisoned" } },
        attacks = {
            -- p. 326
            { id = "shortsword", name = "Shortsword", weapon = "shortsword", melee = true, to_hit = 5, reach = 5,
              damage = { part(1, 6, 3, "piercing") } },
            { id = "shortbow", name = "Shortbow", weapon = "shortbow", ranged = true, to_hit = 5,
              range = { 80, 320 }, ammunition = "arrow", damage = { part(1, 6, 3, "piercing") } },
        },
        ammunition = { arrow = 20 },
    },
    zombie = {
        name = "Zombie", page = 343, size = "medium", creature_type = "undead",
        ac = 8, hp = 15, hit_dice = "2d8+6", speed = 20, initiative = -2,
        abilities = abilities(13, 6, 16, 3, 6, 5),
        saves = abilities(1, -2, 3, -4, 0, -3),
        senses = { darkvision = 60 },
        cr = "1/4", xp = 50,
        defenses = { immunities = { "poison" }, condition_immunities = { "exhaustion", "poisoned" } },
        -- Undead Fortitude: CON save DC 5 + damage taken, unless Radiant or a Critical Hit.
        traits = { undead_fortitude = { dc_base = 5, except_types = { "radiant" } } },
        attacks = {
            -- p. 344
            { id = "slam", name = "Slam", melee = true, to_hit = 3, reach = 5, damage = { part(1, 8, 1, "bludgeoning") } },
        },
    },
    wolf = {
        name = "Wolf", page = 364, size = "medium", creature_type = "beast",
        ac = 12, hp = 11, hit_dice = "2d8+2", speed = 40, initiative = 2,
        abilities = abilities(14, 15, 12, 3, 12, 6),
        saves = abilities(2, 2, 1, -4, 1, -2),
        skills = { perception = 5, stealth = 4 },
        senses = { darkvision = 60 },
        cr = "1/4", xp = 50,
        traits = { pack_tactics = true },
        attacks = {
            { id = "bite", name = "Bite", melee = true, to_hit = 4, reach = 5, damage = { part(1, 6, 2, "piercing") },
              riders = { { kind = "condition", condition = "prone", max_size = "medium" } } },
        },
    },
    giant_rat = {
        name = "Giant Rat", page = 353, size = "small", creature_type = "beast",
        ac = 13, hp = 7, hit_dice = "2d6", speed = 30, climb = 30, initiative = 3,
        abilities = abilities(7, 16, 11, 2, 10, 4),
        saves = abilities(-2, 5, 0, -4, 0, -3),
        skills = { perception = 2 },
        senses = { darkvision = 60 },
        cr = "1/8", xp = 25,
        traits = { pack_tactics = true },
        attacks = {
            { id = "bite", name = "Bite", melee = true, to_hit = 5, reach = 5, damage = { part(1, 4, 3, "piercing") } },
        },
    },
    giant_weasel = {
        name = "Giant Weasel", page = 355, size = "medium", creature_type = "beast",
        ac = 13, hp = 9, hit_dice = "2d8", speed = 40, climb = 30, initiative = 3,
        abilities = abilities(11, 17, 10, 4, 12, 5),
        saves = abilities(0, 3, 0, -3, 1, -3),
        skills = { acrobatics = 5, perception = 3, stealth = 5 },
        senses = { darkvision = 60 },
        cr = "1/8", xp = 25,
        attacks = {
            { id = "bite", name = "Bite", melee = true, to_hit = 5, reach = 5, damage = { part(1, 4, 3, "piercing") } },
        },
    },
    mastiff = {
        name = "Mastiff", page = 357, size = "medium", creature_type = "beast",
        ac = 12, hp = 5, hit_dice = "1d8+1", speed = 40, initiative = 2,
        abilities = abilities(13, 14, 12, 3, 12, 7),
        saves = abilities(1, 2, 1, -4, 3, -2),
        skills = { perception = 5 },
        senses = { darkvision = 60 },
        cr = "1/8", xp = 25,
        attacks = {
            { id = "bite", name = "Bite", melee = true, to_hit = 3, reach = 5, damage = { part(1, 6, 1, "piercing") },
              riders = { { kind = "condition", condition = "prone", max_size = "medium" } } },
        },
    },
    scout = {
        name = "Scout", page = 322, size = "medium", creature_type = "humanoid",
        ac = 13, hp = 16, hit_dice = "3d8+3", speed = 30, initiative = 2,
        abilities = abilities(11, 14, 12, 11, 13, 11),
        saves = abilities(0, 2, 1, 0, 1, 0),
        skills = { nature = 4, perception = 5, stealth = 6, survival = 5 },
        cr = "1/2", xp = 100,
        multiattack = { count = 2, attacks = { "shortsword", "longbow" } },
        attacks = {
            { id = "shortsword", name = "Shortsword", weapon = "shortsword", melee = true, to_hit = 4, reach = 5,
              damage = { part(1, 6, 2, "piercing") } },
            { id = "longbow", name = "Longbow", weapon = "longbow", ranged = true, to_hit = 4, range = { 150, 600 },
              ammunition = "arrow", damage = { part(1, 8, 2, "piercing") } },
        },
        ammunition = { arrow = 20 },
    },
    commoner = {
        name = "Commoner", page = 275, size = "medium", creature_type = "humanoid",
        ac = 10, hp = 4, hit_dice = "1d8", speed = 30, initiative = 0,
        abilities = abilities(10, 10, 10, 10, 10, 10),
        saves = abilities(0, 0, 0, 0, 0, 0),
        cr = "0", xp = 10,
        attacks = {
            { id = "club", name = "Club", weapon = "club", melee = true, to_hit = 2, reach = 5,
              damage = { part(1, 4, 0, "bludgeoning") } },
        },
    },
    ogre = {
        name = "Ogre", page = 312, size = "large", creature_type = "giant",
        ac = 11, hp = 68, hit_dice = "8d10+24", speed = 40, initiative = -1,
        abilities = abilities(19, 8, 16, 5, 7, 7),
        saves = abilities(4, -1, 3, -3, -2, -2),
        senses = { darkvision = 60 },
        cr = "2", xp = 450,
        attacks = {
            { id = "greatclub", name = "Greatclub", weapon = "greatclub", melee = true, to_hit = 6, reach = 5,
              damage = { part(2, 8, 4, "bludgeoning") } },
            { id = "javelin", name = "Javelin", weapon = "javelin", melee = true, ranged = true, to_hit = 6, reach = 5,
              range = { 30, 120 }, count = 3, damage = { part(2, 6, 4, "piercing") } },
        },
    },
    owlbear = {
        name = "Owlbear", page = 313, size = "large", creature_type = "monstrosity",
        ac = 13, hp = 59, hit_dice = "7d10+21", speed = 40, climb = 40, initiative = 1,
        abilities = abilities(20, 12, 17, 3, 12, 7),
        saves = abilities(5, 1, 3, -4, 1, -2),
        skills = { perception = 5 },
        senses = { darkvision = 60 },
        cr = "3", xp = 700,
        multiattack = { count = 2, attacks = { "rend" } },
        attacks = {
            { id = "rend", name = "Rend", melee = true, to_hit = 7, reach = 5, damage = { part(2, 8, 5, "slashing") } },
        },
    },
    wight = {
        name = "Wight", page = 341, size = "medium", creature_type = "undead",
        ac = 14, hp = 82, hit_dice = "11d8+33", speed = 30, initiative = 4,
        abilities = abilities(15, 14, 16, 10, 13, 15),
        saves = abilities(2, 2, 3, 0, 1, 2),
        skills = { perception = 3, stealth = 4 },
        senses = { darkvision = 60 },
        cr = "3", xp = 700,
        defenses = { resistances = { "necrotic" }, immunities = { "poison" },
                     condition_immunities = { "exhaustion", "poisoned" } },
        traits = { sunlight_sensitivity = true },
        multiattack = { count = 2, attacks = { "necrotic_sword", "necrotic_bow" }, replace_one = { "life_drain" } },
        attacks = {
            { id = "necrotic_sword", name = "Necrotic Sword", melee = true, to_hit = 4, reach = 5,
              damage = { part(1, 8, 2, "slashing"), part(1, 8, 0, "necrotic") } },
            { id = "necrotic_bow", name = "Necrotic Bow", ranged = true, to_hit = 4, range = { 150, 600 },
              damage = { part(1, 8, 2, "piercing"), part(1, 8, 0, "necrotic") } },
            { id = "life_drain", name = "Life Drain", save = { ability = "con", dc = 13 }, reach = 5,
              damage = { part(1, 8, 2, "necrotic") }, riders = { { kind = "reduce_max_hp" } } },
        },
    },
    hill_giant = {
        name = "Hill Giant", page = 298, size = "huge", creature_type = "giant",
        ac = 13, hp = 105, hit_dice = "10d12+40", speed = 40, initiative = 2,
        abilities = abilities(21, 8, 19, 5, 9, 6),
        saves = abilities(5, -1, 4, -3, -1, -2),
        skills = { perception = 2 },
        cr = "5", xp = 1800,
        multiattack = { count = 2, attacks = { "tree_club", "trash_lob" } },
        attacks = {
            { id = "tree_club", name = "Tree Club", melee = true, to_hit = 8, reach = 10,
              damage = { part(3, 8, 5, "bludgeoning") },
              riders = { { kind = "condition", condition = "prone", max_size = "large" } } },
            { id = "trash_lob", name = "Trash Lob", ranged = true, to_hit = 8, range = { 60, 240 },
              damage = { part(2, 10, 5, "bludgeoning") },
              riders = { { kind = "condition", condition = "poisoned", ends = "end_of_target_next_turn" } } },
        },
    },
    troll = {
        name = "Troll", page = 333, size = "large", creature_type = "giant",
        ac = 15, hp = 94, hit_dice = "9d10+45", speed = 30, initiative = 1,
        abilities = abilities(18, 13, 20, 7, 9, 7),
        saves = abilities(4, 1, 5, -2, -1, -2),
        skills = { perception = 5 },
        senses = { darkvision = 60 },
        cr = "5", xp = 1800,
        -- Regeneration: 15 HP at the start of each turn unless it took Acid or Fire damage since its
        -- last turn; it dies only if it starts its turn at 0 HP and doesn't regenerate.
        traits = { regeneration = { amount = 15, inhibited_by = { "acid", "fire" } } },
        multiattack = { count = 3, attacks = { "rend" } },
        attacks = {
            { id = "rend", name = "Rend", melee = true, to_hit = 7, reach = 10, damage = { part(2, 6, 4, "slashing") } },
        },
    },
}
