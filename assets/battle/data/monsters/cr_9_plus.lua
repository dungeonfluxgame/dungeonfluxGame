-- SRD 5.2.1 stat blocks of Challenge Ratings 9 and up ("Monsters A-Z" pp. 258-343, "Animals" pp. 344-364).
-- Fields: data/monsters.lua.

local function abilities(str, dex, con, int, wis, cha)
    return { str = str, dex = dex, con = con, int = int, wis = wis, cha = cha }
end

local function part(count, sides, bonus, damage_type, requires)
    return { dice = { count, sides }, bonus = bonus, type = damage_type, requires = requires }
end

return {
}
