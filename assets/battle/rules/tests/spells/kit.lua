-- The spell tests' setup (not a test file: the runner runs *_test.lua only). A battle with one
-- caster hero "caster" at (1, 1) who knows the listed spells: spell attack +6, save DC 14,
-- spellcasting modifier +3 (Intelligence 16), every slot level 1-9 full (4,3,3,3,3,2,2,1,1).
-- `level` (default 5) is the character level cantrips scale with. Dice are rigged with H.rig:
-- the caster's dice are player draws, a monster's are host rolls; both take the next rigged list.

local H = require("rules.tests.helper")
local state = require("rules.state")

local K = {}

K.SLOTS = { 4, 3, 3, 3, 3, 2, 2, 1, 1 }
K.ATTACK, K.DC, K.MOD = 6, 14, 3

--- A monster entry for K.start: K.foe("foe", 5, 1) is a Bandit (AC 12, 11 HP, DEX save +1,
--- WIS +0, CON +1); `kind` picks another stat block.
function K.foe(id, col, row, kind)
    return { id = id, kind = kind or "bandit", col = col, row = row }
end

--- Start a fight. opts: { spells = { ids }, level = 5, foes = { K.foe(...) }, allies = { {id, col, row} } }.
--- With no foes a Bandit "bystander" stands at (18, 9), 85 ft away, so the battle is not over.
function K.start(opts)
    local heroes = { { id = "caster", class = "wizard", level = 5, col = 1, row = 1 } }
    for _, ally in ipairs(opts.allies or {}) do heroes[#heroes + 1] = ally end
    local foes = opts.foes
    if foes == nil or #foes == 0 then foes = { K.foe("bystander", 18, 9) } end
    H.start({ heroes = heroes, monsters = foes })
    local view = H.view("caster")
    local data = require("data.spells")
    local cantrips, prepared = {}, {}
    for _, id in ipairs(opts.spells or {}) do
        assert(data[id], "no spell data " .. id)
        if data[id].level == 0 then cantrips[#cantrips + 1] = id else prepared[#prepared + 1] = id end
    end
    view.stats.level = opts.level or 5
    view.stats.abilities.int = 16
    view.stats.spellcasting = { ability = "int", modifier = K.MOD, attack = K.ATTACK, dc = K.DC,
        cantrips = cantrips, prepared = prepared, slots_max = { table.unpack(K.SLOTS) } }
    view.stats.features = {}
    state.put(view, "stats")
    view.res.slots = { table.unpack(K.SLOTS) }
    state.put(view, "res")
    H.activate("caster")
end

--- Cast as the caster: K.cast("fire_bolt", { target = "foe" }) -> ok, events or false, reason.
function K.cast(spell, fields)
    local action = { kind = "cast", spell = spell }
    for key, value in pairs(fields or {}) do action[key] = value end
    return require("rules").apply("caster", action)
end

--- The caster's next turn (a new round: a slot may be spent again).
function K.next_turn()
    local turn = state.turn()
    turn.round = turn.round + 1
    state.set_turn(turn)
    H.activate("caster")
end

--- Whether the core runs this spell's effect code (rules/spells/all.lua, requests-F.md R3).
function K.custom(id)
    return require("rules.spells").kind_of(require("data.spells")[id]) == "custom"
end

--- Whether statuses carry hooks (requests-F.md R2): a status defined with features.define runs.
function K.status_hooks()
    local features = require("rules.features")
    if not features.get("kit_probe") then
        features.define("kit_probe", { status = true, attack_roll = function(ctx) ctx.probed = true end })
    end
    local view = { id = "kit_probe", stats = { features = {} }, conditions = { kit_probe = { instances = { {} } } } }
    local ctx = features.run("attack_roll", nil, { probed = false }, { view })
    return ctx.probed
end

--- Print PENDING and return true when `ready` is false (the test then returns and passes; it runs
--- by itself once the core has the capability).
function K.pending(ready, what)
    if ready then return false end
    print("PENDING " .. what)
    return true
end

K.CASTS = { action = true, bonus_action = true, reaction = true, minute = true, hour = true }
K.SHAPES = { cone = true, cube = true, cylinder = true, emanation = true, line = true, sphere = true }

--- The problems of one data slice (an empty list when it is sound): the fields every spell needs,
--- its level, its area, and that it resolves: through the core (`kind_of`) or effect code
--- (rules/spells/<slice>.lua). `waiting` lists ids whose effect code waits on the core.
function K.check_slice(slice, waiting)
    local problems = {}
    local function bad(id, what) problems[#problems + 1] = id .. ": " .. what end
    local effects = require("rules.spells.all")
    local kind_of = require("rules.spells").kind_of
    local waits = {}
    for _, id in ipairs(waiting or {}) do waits[id] = true end
    local level = tonumber(slice:sub(6, 6))
    for id, spell in pairs(require("data.spells." .. slice)) do
        if spell.level ~= level then bad(id, "level") end
        for _, field in ipairs({ "name", "school", "page", "cast", "components", "duration", "range" }) do
            if spell[field] == nil then bad(id, "no " .. field) end
        end
        if not K.CASTS[spell.cast] then bad(id, "cast " .. tostring(spell.cast)) end
        if spell.area then
            if not K.SHAPES[spell.area.shape] then bad(id, "area shape") end
            if math.type(spell.area.size) ~= "integer" then bad(id, "area size") end
            if spell.area.origin ~= "self" and spell.area.origin ~= "point" then bad(id, "area origin") end
            if spell.area.shape == "cylinder" and not spell.area.height then bad(id, "cylinder height") end
        end
        local resolves = effects[id] ~= nil or kind_of(spell) ~= nil
        if not resolves and not waits[id] then bad(id, "nothing resolves it") end
    end
    table.sort(problems)
    return problems
end

return K
