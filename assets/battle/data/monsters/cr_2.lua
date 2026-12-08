-- SRD 5.2.1 stat blocks of Challenge Rating 2 ("Monsters A-Z" pp. 258-343, "Animals" pp. 344-364).
-- Fields: data/monsters.lua.

local function abilities(str, dex, con, int, wis, cha)
    return { str = str, dex = dex, con = con, int = int, wis = wis, cha = cha }
end

local function part(count, sides, bonus, damage_type, requires)
    return { dice = { count, sides }, bonus = bonus, type = damage_type, requires = requires }
end

return {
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
}
