-- SRD 5.2.1 stat blocks of Challenge Rating 1/8 ("Monsters A-Z" pp. 258-343, "Animals" pp. 344-364).
-- Fields: data/monsters.lua.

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
}
