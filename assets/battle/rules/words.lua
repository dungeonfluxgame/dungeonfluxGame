-- The battle feed's words for the rules' events (planning/battle-lua.md "Runtime editing"). One
-- plain sentence per event, from a template over its payload: state.emit puts the sentence in the
-- payload's `text` (and a roll's explanation in `detail`), and the host only puts in the
-- combatants' names, as the page numbers creatures that share one ("Goblin 2"). Saving this file
-- changes the words of every event emitted after the save; events the host words itself
-- (attacks, damage, saves, moves) are in df-battle-host's feed.rs.
--
-- A template: `{field}` is a field's value (an id's words, a number as it is, a list joined with
-- commas), `{field!}` the display name of the id it holds (a spell's, a feature's, a condition's,
-- from the data), and `[...]` a part shown only when every field in it is there. A combatant field
-- (who, target, ...) stays `{field}` for the host. A template may be a function of the payload
-- that returns one.

local M = {}

-- Payload fields that hold a combatant id: the host shows the combatant's name.
M.COMBATANT_FIELDS = {
    who = true, target = true, attacker = true, source = true, by = true, reactor = true, mover = true,
    winner = true, caster = true, summoner = true, helper = true, roller = true, marked = true,
}

local function srd_condition(id)
    return require("data.conditions").conditions[id] ~= nil
end

-- The states kept as conditions that read badly as "gains X" / "X fades" (data/conditions.lua
-- `statuses`): their words when they start and when they end. Any other state reads by its
-- display name ("gains Hunter's Mark", "'s Hunter's Mark fades").
M.STATES = {
    helped = { "{source} helps an ally against {who}", "The help on {who} fades" },
    dead = { "{who} is dead", "{who} is no longer dead" },
    stable = { "{who} is stable", "{who} is no longer stable" },
    dodging = { "{who} takes the Dodge action", "{who} stops dodging" },
    hidden = { "{who} is hidden", "{who} is no longer hidden" },
    readied = { "{who} readies an action", "{who}'s readied action lapses" },
    slowed = { "{who} is slowed", "{who} is no longer slowed" },
    sapped = { "{who} is sapped", "{who} is no longer sapped" },
    vexed = { "{who} is vexed", "{who} is no longer vexed" },
    knocked_out = { "{who} is knocked out", "{who} comes round" },
    dazed = { "{who} is dazed", "{who} is no longer dazed" },
    concentrating = { "{who} concentrates", "{who} stops concentrating" },
    resisting = { "{who} is warded by Resistance", "{who}'s Resistance ends" },
    blessed = { "{who} is blessed", "{who}'s Bless ends" },
    baned = { "{who} is baned", "{who}'s Bane ends" },
    guided = { "{who} glows from Guiding Bolt", "The Guiding Bolt glow on {who} fades" },
    chilled = { "{who} is chilled by Ray of Frost", "{who} is no longer chilled" },
    shielded = { "{who} raises a Shield", "{who}'s Shield fades" },
    aided = { "{who} is bolstered by Aid", "{who}'s Aid ends" },
    commanded = { "{who} is under a Command", "{who}'s Command ends" },
}

M.TEMPLATES = {
    abjure_foes = "{who} abjures {target}[: {total} vs DC {dc}]",
    acid_absorption = "{who} absorbs {absorbed} acid damage as healing",
    action_refused = "{who} can't {kind}[: {reason}]",
    agonizing_blast = "{who}'s Agonizing Blast adds {bonus} to {spell!}",
    arcane_recovery = "{who} recovers spell slots with Arcane Recovery",
    attached = "{who} latches onto {target}",
    banished = "{who} is banished[ by {spell!}]",
    bonus_unarmed_strike = "{who} makes a bonus unarmed strike at {target}",
    breath_weapon = "{who} breathes[ a {shape} of] destruction[ for {total} damage]",
    brutal_strike_effect = "{who}'s Brutal Strike: {effect} on {target}",
    brutal_strike_refused = "{who} can't use Brutal Strike[: {reason}]",
    burst_of_ingenuity = "{who} helps {roller} with a Burst of Ingenuity",
    charge = "{who} charges {target}",
    command_followed = "{who} obeys the command[ to {word}]",
    concentration_ended = "{who} stops concentrating on {spell!}[: {reason}]",
    concentration_kept = "{who} keeps concentrating on {spell!}",
    condition_immune = "{who} is immune to being {condition}",
    convert_spell_slot = "{who} turns a level {level} spell slot into sorcery points",
    create_spell_slot = "{who} makes a level {level} spell slot from sorcery points",
    cunning_strike_refused = "{who} can't use Cunning Strike[: {reason}]",
    cutting_words = "{who} uses Cutting Words on {target}",
    dark_ones_own_luck = "{who} calls on the Dark One's Own Luck",
    death_burst = "{who} bursts as it dies",
    deflect_attacks = "{who} deflects {attacker}'s attack",
    deflect_redirect = "{who} sends the deflected attack at {target}",
    detached = "{who} lets go of {target}",
    disciplined_survivor = "{who} rerolls a save with Disciplined Survivor[: {total} vs DC {dc}]",
    divine_sense = "{who} uses Divine Sense",
    divine_spark = "{who} uses Divine Spark on {target}",
    divine_strike = "{who}'s Divine Strike hits {target}",
    draconic_flight = "{who} takes wing[, flying {fly_ft} ft]",
    drag_stopped = "{who} is no longer dragged[ by {by}]",
    dragged = "{who} is dragged[ by {by}]",
    dragon_wings = "{who} spreads dragon wings",
    dropped = "{who} drops what they are holding[ ({reason})]",
    eldritch_smite = "{who}'s Eldritch Smite strikes {target}",
    eldritch_spear = "{who} casts {spell!} from afar with Eldritch Spear",
    empowered_evocation = "{who} empowers {spell!}[ by {bonus}]",
    empowered_spell = "{who} rerolls damage dice with Empowered Spell",
    evergreen_wild_shape = "{who} regains a use of Wild Shape",
    extra_turns = "{who} gains {count} extra turns",
    extra_turns_ended = "{who}'s extra turns end",
    fetid_cloud = "{who} gives off a fetid cloud",
    fire_absorption = "{who} absorbs {absorbed} fire damage as healing",
    fire_burn = "{who}'s fire burns {target}",
    flurry_of_blows = "{who} unleashes a Flurry of Blows on {target}",
    found = "{who} finds {target}",
    free_move = "{who} moves {feet} ft without spending movement",
    frenzy = "{who}'s Frenzy adds damage to the hit on {target}",
    great_weapon_fighting = "{who} rerolls low damage dice with Great Weapon Fighting",
    heal_refused = "{who} can't be healed[: {reason}]",
    holy_nimbus = "{who} blazes with a Holy Nimbus",
    holy_nimbus_restored = "{who} restores Holy Nimbus with a spell slot",
    horde_breaker = "{who} strikes {target} as well with Horde Breaker",
    hurl_through_hell = "{who} hurls {target} through the lower planes",
    improved_blessed_strikes = "{target} gains {amount} temporary HP from {who}'s Blessed Strikes",
    indomitable = "{who} rerolls a save with Indomitable[: {total} vs DC {dc}]",
    indomitable_might = "{who}'s Indomitable Might raises the check to {strength}",
    initiative_order = "The order of turns is set",
    innate_sorcery = "{who} unleashes Innate Sorcery",
    intimidating_presence = "{who} uses Intimidating Presence",
    lands_aid = "{who} uses Land's Aid",
    lay_on_hands = "{who} lays hands on {target}[, healing {healed}]",
    legendary_action = "{who} takes a legendary action[: {name}]",
    legendary_resistance = "{who} turns a failed save into a success with Legendary Resistance",
    legendary_window = "Legendary creatures may act",
    lifedrinker = "{who}'s Lifedrinker strikes {target}",
    luck = "{who} uses Lucky to roll again",
    max_hp_reduced = "{who}'s maximum HP drops by {amount}",
    merge_with_shadows = "{who} merges with the shadows",
    mirror_image = "{attacker}'s attack strikes one of {who}'s duplicates",
    monster_action = "{who} uses {name}",
    nature_magician = "{who} turns Wild Shape into a spell slot with Nature Magician",
    move_stopped = "{who} is stopped[: {reason}]",
    natures_veil = "{who} vanishes behind Nature's Veil",
    one_thing_used = "{who} has spent its {action_kind} this turn",
    open_hand_technique = "{who} uses Open Hand Technique on {target}[: {technique}]",
    overchannel = "{who} overchannels {spell!}",
    overwhelming_strike = "{who} deals {damage} more to {target} with an Overwhelming Strike",
    pact_bond = "{who} calls their pact weapon",
    pact_damage_refused = "{who} can't choose that pact damage[: {choice}]",
    parry = "{who} parries {attacker}'s attack",
    patient_defense = "{who} uses Patient Defense",
    peerless_aim = "{who} uses Peerless Aim against {target}",
    peerless_skill = "{who} uses Peerless Skill",
    perfect_focus = "{who} regains focus with Perfect Focus",
    potent_cantrip = "{caster}'s {spell!} still harms {target}",
    potent_spellcasting = "{who} adds {bonus} to {spell!} with Potent Spellcasting",
    primal_strike = "{who} lands a Primal Strike",
    quivering_palm = "{who} sets Quivering Palm vibrations in {target}",
    quivering_palm_end = "{who} ends Quivering Palm on {target}",
    quivering_palm_refused = "{who} can't use Quivering Palm[: {reason}]",
    rage = "{who} flies into a rage",
    rage_extended = "{who}'s rage goes on",
    rage_regained = "{who} regains a use of Rage",
    reaction_declined = "{reactor} holds back[ its {reaction}]",
    recharge = function(payload)
        if payload.recharged then return "{who} rolls {faces} and recharges {use!}" end
        return "{who} rolls {faces}: {use!} does not recharge"
    end,
    reckless_attack = "{who} attacks recklessly",
    regeneration = "{who} regenerates[ {amount} HP]",
    relentless_endurance = "{who} refuses to fall with Relentless Endurance",
    returned = "{who} returns",
    reverted = "{who} returns to their true form",
    revived = "{who} is revived[ with {hp} HP]",
    rider_not_modelled = "An effect of {who}'s attack on {target} is not played out",
    rider_skipped = "An effect of {who}'s attack on {target} does not apply[: {reason}]",
    sacred_weapon = "{who} blesses their weapon with Sacred Weapon",
    sacred_weapon_radiant = "{who}'s sacred weapon deals radiant damage",
    sanctuary = "{attacker} is turned away from {target} by Sanctuary",
    seeking_spell = "{who} guides {spell!} with Seeking Spell",
    shapechanged = "{who} changes shape[ into {kind}]",
    slot_kept = "{who} keeps the spell slot for {spell!}",
    slow_fall = "{who} slows the fall[, taking {reduction} less damage]",
    spell_countered = "{by} counters {caster}'s {spell!}",
    spell_effect = "{spell!} takes effect[ on {target}]",
    spell_recall = "{who} recalls a spent spell slot",
    stabilize = "{target} is stabilized[ by {helper}]",
    steady_aim = "{who} takes Steady Aim",
    step_of_the_wind = "{who} uses Step of the Wind",
    stone_endurance = "{who} shrugs off damage with Stone's Endurance",
    storm_thunder = "{who} answers {target} with Storm's Thunder",
    stroke_of_luck = "{who} turns failure into success with a Stroke of Luck",
    stunning_strike = "{who} tries a Stunning Strike on {target}",
    stunning_strike_refused = "{who} can't use Stunning Strike[: {reason}]",
    summon_ended = "{who} vanishes[: {reason}]",
    reinforcement = "{who} joins the enemy ranks from the east",
    summoned = "{summoner} summons {who}",
    superior_defense = "{who} takes up Superior Defense",
    superior_hunters_defense = "{who} uses Superior Hunter's Defense",
    superior_hunters_prey = "{who} strikes {target} as well with Superior Hunter's Prey",
    superior_inspiration = "{who} regains Bardic Inspiration",
    teleport = "{who} teleports",
    time_stop_ended = "Time flows again for {who}",
    tireless = "{who} gains temporary HP with Tireless",
    token_moved = "{spell!} moves",
    turn_end = "{who}'s turn ends",
    turn_undead = "{who} turns {target}",
    two_weapon_fighting = "{who} adds their modifier to the off-hand strike",
    uncanny_dodge = "{who} halves {attacker}'s damage with Uncanny Dodge",
    uncanny_metabolism = "{who} regains focus with Uncanny Metabolism",
    wake = "{who} wakes {target}",
    wall_breached = "{spell!} is breached",
    whirlwind_of_sand = "{who} vanishes into a Whirlwind of Sand",
    wild_resurgence = "{who} uses Wild Resurgence",
    wild_shape = "{who} takes a wild shape[: {form!}]",
    wild_shape_end = "{who} leaves their wild shape",
    zone_created = "{spell!} fills the area",
    zone_effect = "{spell!} affects {target}",
    zone_moved = "{spell!} moves",
    stats_refresh_skipped = "{who} keeps the stats it had: {error}",
    bardic_inspiration_roll = "{who} adds Bardic Inspiration: {faces}",
    -- The 15 conditions read "is Prone"; the other states a creature carries (Bardic Inspiration,
    -- Dodge, Bless) are gained and fade.
    condition_added = function(payload)
        if M.STATES[payload.condition] then return M.STATES[payload.condition][1] end
        if srd_condition(payload.condition) then return "{who} is {condition!}" end
        return "{who} gains {condition!}[ (d{sides})]"
    end,
    condition_removed = function(payload)
        if M.STATES[payload.condition] then return M.STATES[payload.condition][2] end
        if srd_condition(payload.condition) then return "{who} is no longer {condition!}" end
        return "{who}'s {condition!} fades"
    end,
}

-- A roll's explanation for the dice tray, by event name.
M.DETAILS = {
    initiative = "d20 + initiative bonus: highest acts first",
}

local function title(id)
    return (id:gsub("_", " "):gsub("(%a)([%w']*)", function(first, rest) return first:upper() .. rest end))
end

--- The display name of rules id `id`: a spell's or a feature's name from its data, else the id in
--- title case ("prone" is Prone).
function M.display_name(id)
    local spell = require("data.spells")[id]
    if type(spell) == "table" and spell.name then return spell.name end
    local feature = require("rules.features").get(id)
    if type(feature) == "table" and feature.name then return feature.name end
    return title(id)
end

local function value_words(key, value, named)
    local kind = type(value)
    if M.COMBATANT_FIELDS[key] and (kind == "string" or kind == "table") then return "{" .. key .. "}" end
    if kind == "string" then return named and M.display_name(value) or (value:gsub("_", " ")) end
    if kind == "table" then
        local items = {}
        for index, item in ipairs(value) do items[index] = value_words(key, item, named) end
        return table.concat(items, ", ")
    end
    if kind == "boolean" then return value and "yes" or "no" end
    return tostring(value)
end

-- `text` with each `{field}` filled from `payload`; nil when a field is missing.
local function fill_fields(text, payload)
    local whole = true
    local out = text:gsub("{([%w_]+)(!?)}", function(key, bang)
        local value = payload[key]
        if value == nil then
            whole = false
            return ""
        end
        return value_words(key, value, bang == "!")
    end)
    if whole then return out end
    return nil
end

--- `template` filled from `payload`: each `[...]` part only when all its fields are there.
function M.fill(template, payload)
    local out, rest = {}, template
    while true do
        local open = rest:find("[", 1, true)
        if not open then break end
        out[#out + 1] = fill_fields(rest:sub(1, open - 1), payload) or ""
        local close = rest:find("]", open + 1, true) or (#rest + 1)
        out[#out + 1] = fill_fields(rest:sub(open + 1, close - 1), payload) or ""
        rest = rest:sub(close + 1)
    end
    out[#out + 1] = fill_fields(rest, payload) or ""
    return table.concat(out)
end

--- The words of event `name` with `payload` (`text`, and `detail` for a roll that has one), or nil
--- for an event the host words itself.
function M.of(name, payload)
    local template = M.TEMPLATES[name]
    if type(template) == "function" then template = template(payload) end
    local detail = M.DETAILS[name]
    return template and M.fill(template, payload) or nil, detail and M.fill(detail, payload) or nil
end

return M
