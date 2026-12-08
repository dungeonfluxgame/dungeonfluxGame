-- SRD 5.2.1 stat blocks of Challenge Ratings 3 and 4 ("Monsters A-Z" pp. 258-343, "Animals" pp. 344-364).
-- Fields: data/monsters.lua.

local function abilities(str, dex, con, int, wis, cha)
    return { str = str, dex = dex, con = con, int = int, wis = wis, cha = cha }
end

local function part(count, sides, bonus, damage_type, requires)
    return { dice = { count, sides }, bonus = bonus, type = damage_type, requires = requires }
end

return {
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
}
