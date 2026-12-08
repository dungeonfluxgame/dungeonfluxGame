-- SRD 5.2.1 stat blocks of Challenge Ratings 5 to 8 ("Monsters A-Z" pp. 258-343, "Animals" pp. 344-364).
-- Fields: data/monsters.lua.

local function abilities(str, dex, con, int, wis, cha)
    return { str = str, dex = dex, con = con, int = int, wis = wis, cha = cha }
end

local function part(count, sides, bonus, damage_type, requires)
    return { dice = { count, sides }, bonus = bonus, type = damage_type, requires = requires }
end

return {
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
