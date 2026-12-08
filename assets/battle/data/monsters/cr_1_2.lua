-- SRD 5.2.1 stat blocks of Challenge Rating 1/2 ("Monsters A-Z" pp. 258-343, "Animals" pp. 344-364).
-- Fields: data/monsters.lua.

local function abilities(str, dex, con, int, wis, cha)
    return { str = str, dex = dex, con = con, int = int, wis = wis, cha = cha }
end

local function part(count, sides, bonus, damage_type, requires)
    return { dice = { count, sides }, bonus = bonus, type = damage_type, requires = requires }
end

return {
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
}
