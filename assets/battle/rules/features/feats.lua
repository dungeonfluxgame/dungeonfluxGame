-- Feats (SRD 5.2.1 pp. 87-88): Origin, General, Fighting Style and Epic Boon feats. A feat's id is
-- its name in snake case; a Fighting Style feat is `fighting_style_<style>` (the Fighter, Paladin and
-- Ranger Fighting Style features grant one).

local features = require("rules.features")
local state = require("rules.state")
local dice = require("rules.dice")
local weapons = require("data.weapons")

-- Savage Attacker (p. 87): once per turn on a weapon hit, roll the weapon's damage dice twice and
-- use either roll; the rules keep the higher (an action may pass `savage = false`).
features.define("savage_attacker", {
    name = "Savage Attacker", page = 87,
    damage_roll = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.weapon or ctx.options.savage == false then return end
        if me.res.turn and me.res.turn.savage_used then return end
        local first = ctx.parts[1]
        if not first or (first.dice[1] or 0) == 0 then return end
        local again = dice.parts(me, "damage", { first }, ctx.critical and 2 or 1)[1]
        local event = { who = me.id, first = ctx.rolled[1].faces, second = again.faces }
        if again.total > ctx.rolled[1].total then
            ctx.rolled[1] = again
            event.kept = "second"
        else
            event.kept = "first"
        end
        me.res.turn = me.res.turn or {}
        me.res.turn.savage_used = true
        state.put(me, "res")
        state.emit(rules_ctx, "savage_attacker", event)
    end,
})

-- Archery (Fighting Style, p. 87): +2 to attack rolls with Ranged weapons.
features.define("fighting_style_archery", {
    name = "Archery", page = 87,
    attack_roll = function(ctx, me)
        local weapon = ctx.entry and ctx.entry.weapon and weapons[ctx.entry.weapon]
        if ctx.attacker.id == me.id and weapon and weapon.kind == "ranged" then ctx.bonus = ctx.bonus + 2 end
    end,
})

-- Defense (Fighting Style, p. 87): +1 AC in armor, already in the build's Armor Class.
features.define("fighting_style_defense", { name = "Defense", page = 87 })
