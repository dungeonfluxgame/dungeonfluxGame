-- SRD 5.2.1 stat blocks of Challenge Rating 1/4 ("Monsters A-Z" pp. 258-343, "Animals" pp. 344-364).
-- Fields: data/monsters.lua.

local function abilities(str, dex, con, int, wis, cha)
    return { str = str, dex = dex, con = con, int = int, wis = wis, cha = cha }
end

local function part(count, sides, bonus, damage_type, requires)
    return { dice = { count, sides }, bonus = bonus, type = damage_type, requires = requires }
end

return {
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
}
