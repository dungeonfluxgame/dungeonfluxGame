-- SRD 5.2.1 stat blocks printed inside spells: the creatures a spell summons or animates. Fields:
-- data/monsters.lua. They have no Challenge Rating ("CR None (XP 0; PB equals your Proficiency
-- Bonus)"): `cr = "0"`, `xp = 0` keep rules/stats.lua working, and `summon` marks the entry so
-- nothing picks it as an ordinary CR 0 creature (Wild Shape, Polymorph, encounter building).
--
-- The numbers that follow the spell or its caster are not fixed; `summon` says how to set them when
-- rules/summons.lua makes the creature (agent G's code), from the slot level L and the summoner:
--   summon = { spell, level (the spell's own level),
--     ac = { base, per_level, above }  -- AC = base + per_level * (L - above)
--     hp = { base, per_level, above }  -- HP = base + per_level * (L - above)
--     multiattack = "half_level"       -- the Multiattack count is L // 2 (round down)
--     fly = { ft, from_level }         -- a Fly Speed only when L >= from_level (Find Steed)
--     proficiency = "summoner" }       -- the Proficiency Bonus is the summoner's
--   attack to_hit = "spell_attack"     -- the summoner's spell attack modifier
--   save dc = "spell_dc"               -- the summoner's spell save DC
--   damage part add_level = true       -- + L;  add_modifier = true: + the summoner's spellcasting modifier
--   damage part type = "chosen"        -- one of the entry's `damage_types`, chosen at the cast
--   upcast_dice = n                    -- the part gains n dice per slot level above summon.level
--   forms = { [form] = fields }        -- the form chosen at the cast (cast action field `form`): its
--                                         fields replace the block's; in `attacks` and `actions` an
--                                         entry replaces the one with its id, the others are added
--   multiattack.with_action = id       -- the Multiattack also uses that action (Breath Weapon)
-- `ac` and `hp` are the values at summon.level, so each entry is the block of a base-level cast.
-- The PB-free numbers (abilities, saves, senses) are copied as printed.
--
--
-- Spell tokens (`token = {}`, rules/features/HOOKS.md "Spell tokens"): the things a spell places that
-- the SRD gives no stat block, intangible or a spell's own force (Spiritual Weapon, Arcane Sword, Arcane
-- Hand, Faithful Hound, Conjure Fey, Conjure Elemental, Mislead). A token has no Hit Points, cannot be
-- targeted and takes no turn; the caster commands it through the spell's `token = { cost, move }`, and
-- the attack it makes is the spell's own. `token = { targetable = true, ac, hp = n | "caster_max" }` is
-- an object that can be attacked and destroyed (Arcane Hand). Only the size, senses, the Fey and
-- Elemental types and Arcane Hand's AC, Hit Points, Strength and Dexterity come from the spell text; the
-- rest (and "construct" where the text names no type) are neutral placeholders no rule reads for a token
-- (stats.monster needs a whole block).

local function abilities(str, dex, con, int, wis, cha)
    return { str = str, dex = dex, con = con, int = int, wis = wis, cha = cha }
end

local function part(count, sides, bonus, damage_type)
    return { dice = { count, sides }, bonus = bonus, type = damage_type }
end

local SPELL_LEVEL = { add_level = true }

local function scaled(base, fields)
    for key, value in pairs(fields) do base[key] = value end
    return base
end

-- A spell token's block: the text's own fields over neutral placeholders.
local function token(fields)
    local entry = { size = "medium", alignment = "unaligned", ac = 10, speed = 0, initiative = 0,
        abilities = abilities(10, 10, 10, 10, 10, 10), saves = abilities(0, 0, 0, 0, 0, 0), senses = {},
        cr = "0", xp = 0, attacks = {}, token = {} }
    for key, value in pairs(fields) do entry[key] = value end
    return entry
end

-- Otherworldly Slam: 1d8 + the spell's level, Radiant (Celestial), Psychic (Fey) or Necrotic (Fiend).
local function steed_slam(damage_type)
    return { id = "otherworldly_slam", name = "Otherworldly Slam", melee = true, to_hit = "spell_attack", reach = 5,
        damage = { scaled(part(1, 8, 0, damage_type), SPELL_LEVEL) } }
end

return {
    -- Animate Objects (p. 108): Huge or smaller Construct. "Medium or smaller" is one form here.
    animated_object = {
        name = "Animated Object", page = 108, size = "medium", creature_type = "construct",
        alignment = "unaligned", ac = 15, hp = 10, speed = 30, initiative = 0,
        abilities = abilities(16, 10, 10, 3, 3, 1),
        saves = abilities(3, 0, 0, -4, -4, -5),
        defenses = { immunities = { "poison", "psychic" },
            condition_immunities = { "charmed", "exhaustion", "frightened", "paralyzed", "poisoned" } },
        senses = { blindsight = 30, passive_perception = 6 },
        cr = "0", xp = 0,
        summon = { spell = "animate_objects", level = 5, proficiency = "summoner" },
        attacks = {
            { id = "slam", name = "Slam", melee = true, to_hit = "spell_attack", reach = 5,
              damage = { scaled(part(1, 4, 3, "force"), { upcast_dice = 1 }) } },
        },
        forms = {
            large = { size = "large", hp = 20, attacks = { { id = "slam", name = "Slam", melee = true,
                to_hit = "spell_attack", reach = 5,
                damage = { scaled(part(2, 6, 3, "force"), { add_modifier = true, upcast_dice = 1 }) } } } },
            huge = { size = "huge", hp = 40, attacks = { { id = "slam", name = "Slam", melee = true,
                to_hit = "spell_attack", reach = 5,
                damage = { scaled(part(2, 12, 3, "force"), { add_modifier = true, upcast_dice = 1 }) } } } },
        },
    },

    -- Find Steed (p. 130): Large Celestial, Fey or Fiend (the caster's choice), Neutral.
    otherworldly_steed = {
        name = "Otherworldly Steed", page = 130, size = "large", creature_type = "celestial",
        alignment = "neutral", ac = 12, hp = 25, speed = 60, initiative = 1,
        abilities = abilities(18, 12, 14, 6, 12, 8),
        saves = abilities(4, 1, 2, -2, 1, -1),
        senses = { passive_perception = 11 },
        cr = "0", xp = 0,
        summon = { spell = "find_steed", level = 2, proficiency = "summoner",
            ac = { base = 10, per_level = 1, above = 0 }, hp = { base = 5, per_level = 10, above = 0 },
            fly = { ft = 60, from_level = 4 } },
        traits = { life_bond = { range = 5 } },
        attacks = { steed_slam("radiant") },
        forms = {
            celestial = { creature_type = "celestial", actions = {
                { id = "healing_touch", name = "Healing Touch", bonus_action = true, per_day = 1, range = 5,
                  heal = scaled({ dice = { 2, 8 }, bonus = 0 }, SPELL_LEVEL) } } },
            fey = { creature_type = "fey", attacks = { steed_slam("psychic") }, actions = {
                { id = "fey_step", name = "Fey Step", bonus_action = true, per_day = 1, teleport = 60,
                  with_rider = true } } },
            fiend = { creature_type = "fiend", attacks = { steed_slam("necrotic") }, actions = {
                { id = "fell_glare", name = "Fell Glare", bonus_action = true, per_day = 1, range = 60,
                  save = { ability = "wis", dc = "spell_dc" },
                  riders = { { kind = "condition", condition = "frightened", ends = "end_of_source_next_turn" } } } } },
        },
    },

    -- Giant Insect (p. 135): a giant centipede, spider or wasp, Large Beast, Unaligned.
    giant_insect = {
        name = "Giant Insect", page = 135, size = "large", creature_type = "beast", alignment = "unaligned",
        ac = 15, hp = 30, speed = 40, climb = 40, initiative = 1,
        abilities = abilities(17, 13, 15, 4, 14, 3),
        saves = abilities(3, 1, 2, -3, 2, -4),
        senses = { darkvision = 60, passive_perception = 12 },
        cr = "0", xp = 0,
        summon = { spell = "giant_insect", level = 4, proficiency = "summoner", multiattack = "half_level",
            ac = { base = 11, per_level = 1, above = 0 }, hp = { base = 30, per_level = 10, above = 4 } },
        traits = { spider_climb = true },
        multiattack = { count = 2, attacks = { "poison_jab", "web_bolt" } },
        attacks = {
            { id = "poison_jab", name = "Poison Jab", melee = true, to_hit = "spell_attack", reach = 10,
              damage = { scaled(part(1, 6, 3, "piercing"), SPELL_LEVEL), part(1, 4, 0, "poison") } },
        },
        forms = {
            centipede = { actions = {
                { id = "venomous_spew", name = "Venomous Spew", bonus_action = true, range = 10,
                  save = { ability = "con", dc = "spell_dc" },
                  riders = { { kind = "condition", condition = "poisoned", ends = "start_of_source_next_turn" } } } } },
            spider = { attacks = {
                { id = "web_bolt", name = "Web Bolt", ranged = true, to_hit = "spell_attack", range = { 60, 60 },
                  damage = { scaled(part(1, 10, 3, "bludgeoning"), SPELL_LEVEL) },
                  riders = { { kind = "speed_zero", ends = "start_of_source_next_turn" } } } } },
            wasp = { fly = 40 },
        },
    },

    -- Summon Dragon (p. 166): Large Dragon, Neutral.
    draconic_spirit = {
        name = "Draconic Spirit", page = 166, size = "large", creature_type = "dragon", alignment = "neutral",
        ac = 19, hp = 50, speed = 30, fly = 60, swim = 30, initiative = 2,
        abilities = abilities(19, 14, 17, 10, 14, 14),
        saves = abilities(4, 2, 3, 0, 2, 2),
        defenses = { resistances = { "acid", "cold", "fire", "lightning", "poison" },
            condition_immunities = { "charmed", "frightened", "poisoned" } },
        senses = { blindsight = 30, darkvision = 60, passive_perception = 12 },
        cr = "0", xp = 0,
        summon = { spell = "summon_dragon", level = 5, proficiency = "summoner", multiattack = "half_level",
            ac = { base = 14, per_level = 1, above = 0 }, hp = { base = 50, per_level = 10, above = 5 } },
        damage_types = { "acid", "cold", "fire", "lightning", "poison" },
        traits = { shared_resistances = true },
        multiattack = { count = 2, attacks = { "rend" }, with_action = "breath_weapon" },
        attacks = {
            { id = "rend", name = "Rend", melee = true, to_hit = "spell_attack", reach = 10,
              damage = { scaled(part(1, 6, 4, "piercing"), SPELL_LEVEL) } },
        },
        actions = {
            { id = "breath_weapon", name = "Breath Weapon", save = { ability = "dex", dc = "spell_dc" },
              area = { shape = "cone", size = 30, origin = "self" }, damage = { part(2, 6, 0, "chosen") },
              half = true },
        },
    },

    -- Spell tokens. Spiritual Weapon (p. 165): "a floating, spectral force that resembles a weapon".
    spiritual_weapon = token({ name = "Spiritual Weapon", page = 165, creature_type = "construct",
        summon = { spell = "spiritual_weapon", level = 2 } }),
    -- Arcane Sword (p. 110): "a spectral sword that hovers within range".
    arcane_sword = token({ name = "Arcane Sword", page = 110, creature_type = "construct",
        summon = { spell = "arcane_sword", level = 7 } }),
    -- Arcane Hand (p. 110): "a Large hand", an object with AC 20, Hit Points equal to the caster's Hit
    -- Point maximum, Strength 26 and Dexterity 10, that "doesn't occupy its space": a targetable token.
    arcane_hand = token({ name = "Arcane Hand", page = 110, size = "large", creature_type = "construct", ac = 20,
        abilities = abilities(26, 10, 10, 10, 10, 10), saves = abilities(8, 0, 0, 0, 0, 0),
        token = { targetable = true, ac = 20, hp = "caster_max" },
        summon = { spell = "arcane_hand", level = 5 } }),
    -- Faithful Hound (p. 129): "a phantom watchdog", "intangible and invulnerable", Truesight 30 ft.
    phantom_hound = token({ name = "Phantom Hound", page = 129, creature_type = "construct",
        senses = { truesight = 30 }, summon = { spell = "faithful_hound", level = 4 } }),
    -- Conjure Fey (p. 118): "a Medium spirit from the Feywild" that "looks like a Fey creature".
    fey_spirit = token({ name = "Fey Spirit", page = 118, creature_type = "fey",
        summon = { spell = "conjure_fey", level = 6 } }),
    -- Conjure Elemental (p. 118): "a Large, intangible spirit from the Elemental Planes".
    elemental_spirit = token({ name = "Elemental Spirit", page = 118, size = "large", creature_type = "elemental",
        summon = { spell = "conjure_elemental", level = 5 } }),
    -- Mislead (p. 150): "an illusory double of you", "intangible and invulnerable".
    illusory_double = token({ name = "Illusory Double", page = 150, creature_type = "construct",
        summon = { spell = "mislead", level = 5 } }),
}
