-- Weapon proficiencies by class (SRD 5.2.1, the "Weapon Proficiencies" row of each class's Core
-- Traits table). Each entry lists what the class is proficient with: a category ("simple",
-- "martial") or { category, properties = { any of } } (a weapon of that category with one of those
-- properties: Monk, Martial with Light; Rogue, Martial with Finesse or Light).
return {
    barbarian = { "simple", "martial" },
    bard = { "simple" },
    cleric = { "simple" },
    druid = { "simple" },
    fighter = { "simple", "martial" },
    monk = { "simple", { category = "martial", properties = { "light" } } },
    paladin = { "simple", "martial" },
    ranger = { "simple", "martial" },
    rogue = { "simple", { category = "martial", properties = { "finesse", "light" } } },
    sorcerer = { "simple" },
    warlock = { "simple" },
    wizard = { "simple" },
}
