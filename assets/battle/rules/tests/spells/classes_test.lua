-- The `classes` of every spell (data/spells.lua): the class spell lists of the SRD 5.2.1 header line
-- ("Level 2 Illusion (Bard, Sorcerer, Warlock, Wizard)", "Spell Descriptions" pp. 107-175). The full
-- list was taken from that line for each spell; the checks below hold the shape and samples of it.
local H = require("rules.tests.helper")
local spells = require("data.spells")

local CLASSES = { bard = true, cleric = true, druid = true, paladin = true, ranger = true, sorcerer = true,
    warlock = true, wizard = true }

H.test("every spell has a sorted, non-empty list of spellcasting classes", function()
    local bad = {}
    for id, spell in pairs(spells) do
        local list = spell.classes
        if type(list) ~= "table" or #list == 0 then
            bad[#bad + 1] = id .. ": no classes"
        else
            for index, class in ipairs(list) do
                if not CLASSES[class] then bad[#bad + 1] = id .. ": unknown class " .. tostring(class) end
                if index > 1 and list[index - 1] >= class then bad[#bad + 1] = id .. ": not sorted or repeated" end
            end
        end
    end
    table.sort(bad)
    t.eq(bad, {})
end)

-- The header lines, as the SRD prints them.
local SAMPLES = {
    acid_splash = { "sorcerer", "wizard" },                               -- Evocation Cantrip (Sorcerer, Wizard)
    eldritch_blast = { "warlock" },                                       -- Evocation Cantrip (Warlock)
    aid = { "bard", "cleric", "druid", "paladin", "ranger" },             -- Level 2 Abjuration (...)
    cure_wounds = { "bard", "cleric", "druid", "paladin", "ranger" },     -- Level 1 Abjuration (...)
    dragon_s_breath = { "sorcerer", "wizard" },                           -- Level 2 Transmutation
    divine_word = { "cleric" },                                           -- Level 7 Evocation (Cleric)
    fireball = { "sorcerer", "wizard" },                                  -- Level 3 Evocation
    spirit_guardians = { "cleric" },                                      -- Level 3 Conjuration (Cleric)
    ensnaring_strike = { "ranger" },                                      -- Level 1 Conjuration (Ranger)
    wish = { "sorcerer", "wizard" },                                      -- Level 9 Conjuration
}

H.test("sample spells list the classes of their SRD header line", function()
    for id, classes in pairs(SAMPLES) do
        t.ok(spells[id] ~= nil, id)
        t.eq(spells[id].classes, classes, id)
    end
end)
