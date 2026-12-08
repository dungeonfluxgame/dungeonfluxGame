-- Weapons table, SRD 5.2.1 p. 91 (properties p. 89, mastery properties p. 90).
-- Keyed by weapon id. dice = { count, sides }; versatile = two-handed melee dice.
-- range = { normal, long } in feet for Thrown and Ammunition weapons.
-- properties: finesse, light, heavy, reach, thrown, two_handed, ammunition, loading.
-- ammunition names the piece it uses (arrow, bolt, bullet, needle).

local function weapon(category, kind, count, sides, damage_type, properties, mastery, extra)
    local entry = {
        category = category,
        kind = kind,
        dice = { count, sides },
        damage_type = damage_type,
        properties = properties,
        mastery = mastery,
    }
    for key, value in pairs(extra or {}) do entry[key] = value end
    return entry
end

local function props(...)
    local set = {}
    for _, name in ipairs({ ... }) do set[name] = true end
    return set
end

return {
    -- Simple melee weapons
    club = weapon("simple", "melee", 1, 4, "bludgeoning", props("light"), "slow"),
    dagger = weapon("simple", "melee", 1, 4, "piercing", props("finesse", "light", "thrown"), "nick", { range = { 20, 60 } }),
    greatclub = weapon("simple", "melee", 1, 8, "bludgeoning", props("two_handed"), "push"),
    handaxe = weapon("simple", "melee", 1, 6, "slashing", props("light", "thrown"), "vex", { range = { 20, 60 } }),
    javelin = weapon("simple", "melee", 1, 6, "piercing", props("thrown"), "slow", { range = { 30, 120 } }),
    light_hammer = weapon("simple", "melee", 1, 4, "bludgeoning", props("light", "thrown"), "nick", { range = { 20, 60 } }),
    mace = weapon("simple", "melee", 1, 6, "bludgeoning", {}, "sap"),
    quarterstaff = weapon("simple", "melee", 1, 6, "bludgeoning", props("versatile"), "topple", { versatile = { 1, 8 } }),
    sickle = weapon("simple", "melee", 1, 4, "slashing", props("light"), "nick"),
    spear = weapon("simple", "melee", 1, 6, "piercing", props("thrown", "versatile"), "sap", { range = { 20, 60 }, versatile = { 1, 8 } }),
    -- Simple ranged weapons
    dart = weapon("simple", "ranged", 1, 4, "piercing", props("finesse", "thrown"), "vex", { range = { 20, 60 } }),
    light_crossbow = weapon("simple", "ranged", 1, 8, "piercing", props("ammunition", "loading", "two_handed"), "slow", { range = { 80, 320 }, ammunition = "bolt" }),
    shortbow = weapon("simple", "ranged", 1, 6, "piercing", props("ammunition", "two_handed"), "vex", { range = { 80, 320 }, ammunition = "arrow" }),
    sling = weapon("simple", "ranged", 1, 4, "bludgeoning", props("ammunition"), "slow", { range = { 30, 120 }, ammunition = "bullet" }),
    -- Martial melee weapons
    battleaxe = weapon("martial", "melee", 1, 8, "slashing", props("versatile"), "topple", { versatile = { 1, 10 } }),
    flail = weapon("martial", "melee", 1, 8, "bludgeoning", {}, "sap"),
    glaive = weapon("martial", "melee", 1, 10, "slashing", props("heavy", "reach", "two_handed"), "graze"),
    greataxe = weapon("martial", "melee", 1, 12, "slashing", props("heavy", "two_handed"), "cleave"),
    greatsword = weapon("martial", "melee", 2, 6, "slashing", props("heavy", "two_handed"), "graze"),
    halberd = weapon("martial", "melee", 1, 10, "slashing", props("heavy", "reach", "two_handed"), "cleave"),
    lance = weapon("martial", "melee", 1, 10, "piercing", props("heavy", "reach", "two_handed"), "topple"),
    longsword = weapon("martial", "melee", 1, 8, "slashing", props("versatile"), "sap", { versatile = { 1, 10 } }),
    maul = weapon("martial", "melee", 2, 6, "bludgeoning", props("heavy", "two_handed"), "topple"),
    morningstar = weapon("martial", "melee", 1, 8, "piercing", {}, "sap"),
    pike = weapon("martial", "melee", 1, 10, "piercing", props("heavy", "reach", "two_handed"), "push"),
    rapier = weapon("martial", "melee", 1, 8, "piercing", props("finesse"), "vex"),
    scimitar = weapon("martial", "melee", 1, 6, "slashing", props("finesse", "light"), "nick"),
    shortsword = weapon("martial", "melee", 1, 6, "piercing", props("finesse", "light"), "vex"),
    trident = weapon("martial", "melee", 1, 8, "piercing", props("thrown", "versatile"), "topple", { range = { 20, 60 }, versatile = { 1, 10 } }),
    warhammer = weapon("martial", "melee", 1, 8, "bludgeoning", props("versatile"), "push", { versatile = { 1, 10 } }),
    war_pick = weapon("martial", "melee", 1, 8, "piercing", props("versatile"), "sap", { versatile = { 1, 10 } }),
    whip = weapon("martial", "melee", 1, 4, "slashing", props("finesse", "reach"), "slow"),
    -- Martial ranged weapons
    blowgun = weapon("martial", "ranged", 0, 0, "piercing", props("ammunition", "loading"), "vex", { range = { 25, 100 }, ammunition = "needle", flat_damage = 1 }),
    hand_crossbow = weapon("martial", "ranged", 1, 6, "piercing", props("ammunition", "light", "loading"), "vex", { range = { 30, 120 }, ammunition = "bolt" }),
    heavy_crossbow = weapon("martial", "ranged", 1, 10, "piercing", props("ammunition", "heavy", "loading", "two_handed"), "push", { range = { 100, 400 }, ammunition = "bolt" }),
    longbow = weapon("martial", "ranged", 1, 8, "piercing", props("ammunition", "heavy", "two_handed"), "slow", { range = { 150, 600 }, ammunition = "arrow" }),
    musket = weapon("martial", "ranged", 1, 12, "piercing", props("ammunition", "loading", "two_handed"), "slow", { range = { 40, 120 }, ammunition = "bullet" }),
    pistol = weapon("martial", "ranged", 1, 10, "piercing", props("ammunition", "loading"), "vex", { range = { 30, 90 }, ammunition = "bullet" }),
}
