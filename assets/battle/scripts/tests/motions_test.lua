-- host.motion (planning/battle-lua.md, "Motion cues") and the choreography of scripts/motions.lua,
-- against the shipped motion database: cues ride the feed event they show, every key is checked,
-- and no cue touches the rules' dice.
local H = require("rules.tests.helper")
local motions = require("motions")
t.motions{ scimitar = "one_handed_blade", shortbow = "bow", greatsword = "two_handed_blade",
    flail = "one_handed_hafted", spear = "polearm", javelin = "thrown" }
local T = {}

local function start(monsters)
    H.start({
        heroes = { { id = "hero", col = 4, row = 4 } },
        monsters = monsters or { { id = "goblin", kind = "goblin", col = 5, row = 4 },
            { id = "wolf", kind = "wolf", col = 4, row = 5 } },
    })
end

local function newest()
    local feed = ecs.get_resource("battle.feed")
    return feed[#feed]
end

-- The cues of the newest event named `name`, and the event.
local function cues_of(name)
    local feed = ecs.get_resource("battle.feed")
    for index = #feed, 1, -1 do
        if feed[index].name == name then return feed[index].payload.motions or {}, feed[index] end
    end
    return {}, nil
end

local function cue_for(cues, actor)
    for _, cue in ipairs(cues) do
        if cue.actor == actor then return cue end
    end
    return nil
end

function T.charge_requires_an_approach_and_only_the_first_blow_uses_it()
    local a, b, c = {col=1,row=2}, {col=2,row=2}, {col=3,row=2}
    local target = {col=4,row=2}
    local feed = {
        { seq=1, name="move", payload={ who="hero", from=a, to=c, path={b,c} } },
        { seq=2, name="rage", payload={ who="hero" } },
        { seq=3, name="attack_roll", payload={ attacker="hero" } },
    }
    t.ok(motions.charge_path(feed, 3, "hero", target))
    t.eq(motions.charge_path(feed, 4, "hero", target), false)
    t.eq(motions.charge_path(feed, 3, "other", target), false)
    t.eq(motions.charge_path(feed, 3, "hero", a), false)
    feed[2].name = "turn_end"
    t.eq(motions.charge_path(feed, 3, "hero", target), false)
end

function T.a_rushing_melee_attack_uses_the_matching_charge_once()
    start()
    local a, b, c = {col=7,row=4}, {col=6,row=4}, {col=5,row=4}
    host.event("move", { who = "goblin", from = a, to = c, path = { b, c } })
    local attack = { attacker = "goblin", target = "hero", attack = "scimitar", hit = true }
    host.event("attack_roll", attack)
    motions.tick()
    local first = t.ok(cue_for(cues_of("attack_roll"), "goblin"))
    local charge = host.motion.info("one_handed_blade", "charge")
    if charge and charge.weapon_class == "one_handed_blade" then
        t.eq(first.move, "charge")
        t.eq(first.weapon_class, "one_handed_blade")
        t.ok(first.release_ms and first.release_ms > 0)
    else
        t.ok(first.move ~= "charge")
    end
    host.event("attack_roll", attack)
    motions.tick()
    local next_blow = t.ok(cue_for(cues_of("attack_roll"), "goblin"))
    t.ok(next_blow.move ~= "charge")
end

function T.an_armed_combatant_plays_its_weapon_class_move()
    start()
    host.event("probe", { kind = "probe" })
    local facts = t.ok(host.motion.play("goblin", { move = "strike", direction = "right_to_left",
        variation = 0, target = "hero", delay_ms = 120 }))
    t.eq(facts.move, "strike_right_to_left")
    t.eq(facts.weapon_class, "one_handed_blade")
    t.eq(facts.variation, 0)
    t.eq(facts.delay_ms, 120)
    t.eq(facts.loops, false)
    t.ok(facts.takes >= 1, "no takes")
    t.ok(facts.duration_ms > 0, "no length")
    t.ok(facts.release_ms and facts.release_ms > 0 and facts.release_ms < facts.duration_ms,
        "a strike lands inside its length: " .. tostring(facts.release_ms))
    local event = newest()
    t.eq(facts.event, event.seq)
    t.eq(event.payload.motions, { { id = facts.id, actor = "goblin", move = "strike_right_to_left",
        weapon_class = "one_handed_blade", clip = facts.clip, variation = 0, loop = false, stop = false,
        delay_ms = 120, duration_ms = facts.duration_ms, release_ms = facts.release_ms,
        target = "hero" } })
end

function T.nonhumanoid_bodies_and_the_bad_roll_never_play_humanoid_moves()
    start()
    host.event("probe", { kind = "probe" })
    t.eq(host.motion.weapon_class("wolf"), nil)
    t.eq(require("rules.stats").monster("wolf").body, "quadruped")
    t.eq(require("rules.stats").monster("goblin").body, "humanoid")
    t.eq(require("rules.stats").monster("warhorse_skeleton").body, "quadruped")
    t.eq(require("rules.stats").monster("animated_flying_sword").body, "other")
    t.eq(require("rules.stats").monster("skeleton").body, "humanoid")
    local facts, why = host.motion.play("wolf", { move = "jab" })
    t.eq(facts, nil)
    t.eq(why, "no_motion")
    t.eq(host.motion.play("hero", { move = "roll_dodge" }), nil)
    t.eq(host.motion.info(nil, "roll_dodge"), nil)
    for _, move in ipairs(host.motion.moves(nil)) do t.ok(move ~= "roll_dodge") end
    t.eq(newest().payload.motions, nil)
    -- A weapon the weapons data lacks (a bite) is no class, whatever the combatant holds.
    t.eq(host.motion.weapon_class("goblin", "bite"), nil)
    t.eq(host.motion.weapon_class("goblin"), "one_handed_blade")
    t.eq(host.motion.weapon_class("goblin", "shortbow"), "bow")
end

function T.an_unknown_key_is_an_error_naming_the_valid_ones()
    start()
    host.event("probe", { kind = "probe" })
    local raised = t.fails(function() host.motion.play("goblin", { move = "moonwalk" }) end,
        "unknown move 'moonwalk'")
    t.ok(string.find(tostring(raised), "death_collapse", 1, true), "the error lists the move keys")
    raised = t.fails(function() host.motion.play("goblin", { move = "strike", direction = "sideways" }) end,
        "unknown direction of strike 'sideways'")
    t.ok(string.find(tostring(raised), "left_to_right", 1, true), "the error lists the directions")
    t.fails(function() host.motion.play("nobody", { move = "jab" }) end, "unknown combatant 'nobody'")
    t.fails(function() host.motion.play("goblin", { move = "jab", speed = 2 }) end, "speed")
    t.fails(function() host.motion.moves("lightsaber") end, "unknown weapon class 'lightsaber'")
    t.fails(function() host.motion.moves(nil, "ballet") end, "unknown motion kind 'ballet'")
    t.eq(newest().payload.motions, nil, "a refused cue reached the feed")
end

function T.a_move_the_class_lacks_is_nil_and_a_reason()
    start()
    host.event("probe", { kind = "probe" })
    -- No unarmed creature has a bow's loose, and the database has none for any weapon.
    local facts, reason = host.motion.play("wolf", { move = "loose" })
    t.eq(facts, nil)
    t.eq(reason, "no_motion")
    facts, reason = host.motion.play("goblin", { move = "walk" })
    t.eq(facts, nil)
    t.eq(reason, "not_an_action")
    facts, reason = host.motion.play("goblin", { move = "jab", event = 999999 })
    t.eq(facts, nil)
    t.eq(reason, "no_event")
    t.eq(newest().payload.motions, nil)
end

function T.a_loop_holds_until_it_is_stopped()
    start()
    host.event("probe", { kind = "probe" })
    local facts = t.ok(host.motion.play("hero", { move = "victory", loop = true }))
    t.eq(facts.loops, true)
    t.eq(host.motion.stop("hero"), true)
    local cues = newest().payload.motions
    t.eq(#cues, 2)
    t.eq(cues[1].loop, true)
    t.eq(cues[2], { id = facts.id + 1, actor = "hero", variation = 0, loop = false, stop = true,
        delay_ms = 0, duration_ms = 0 })
end

function T.the_queries_answer_from_the_database()
    start()
    local attacks = host.motion.moves("one_handed_blade", "attack")
    t.ok(#attacks > 0, "a blade has attacks")
    local has = {}
    for _, key in ipairs(attacks) do has[key] = true end
    t.ok(has.strike_right_to_left and has.thrust, "a blade's own strikes are listed")
    local info = t.ok(host.motion.info("one_handed_blade", "strike_right_to_left", 0))
    t.eq(info.kind, "attack")
    t.eq(info.action, true)
    t.ok(info.release_ms and info.release_ms > 0, "a strike has a release")
    local answers = t.ok(host.motion.answers("one_handed_blade", "one_handed_blade", "strike_right_to_left"))
    t.ok(#answers > 0, "a strike can be answered")
    for _, answer in ipairs(answers) do
        t.ok(answer.move ~= "roll_dodge")
        t.ok(answer.kind == "dodge" or answer.kind == "parry", "an answer's kind: " .. tostring(answer.kind))
        t.ok(answer.duration_ms > 0 and answer.move ~= nil, "an answer names its move and length")
    end
    local none, reason = host.motion.answers(nil, nil, "victory")
    t.eq(none, nil)
    t.eq(reason, "not_an_attack")
    local spells = host.motion.spells(nil, { direction = "forward" })
    t.ok(#spells > 0, "there are forward spells")
    for _, key in ipairs(spells) do
        t.eq(host.motion.info(nil, key).spell.direction, "forward")
    end
    t.fails(function() host.motion.spells(nil, { direction = "widdershins" }) end,
        "unknown spell direction 'widdershins'")
end

-- The host seed includes the feed's cue number. rules.begin resets the
-- encounter but keeps the feed. Run each probe in a fresh test world,
-- which resets both the seed and the cue counter as a replay does.
local function seeded_takes()
    start()
    host.event("probe", { kind = "probe" })
    local out = {}
    for index = 1, 6 do
        local facts = t.ok(host.motion.play(index % 2 == 0 and "goblin" or "hero", { move = "slash" }))
        t.eq(facts.id, index, "cue did not start in a fresh feed")
        t.ok(facts.variation < facts.takes, "the take is one the move has")
        out[index] = facts.variation
    end
    return out
end

local first_takes
function T.the_take_is_the_same_for_the_same_battle_a()
    first_takes = seeded_takes()
end

function T.the_take_is_the_same_for_the_same_battle_b()
    t.eq(seeded_takes(), first_takes, "the same cues chose other takes")
end

local dice_after_cues

function T.motion_calls_leave_the_dice_stream_alone_a()
    start()
    host.event("probe", { kind = "probe" })
    for _ = 1, 5 do
        t.ok(host.motion.play("goblin", { move = "strike", direction = "down" }))
        t.ok(host.motion.play("hero", { move = "jab" }))
        host.motion.moves(nil, "attack")
        host.motion.answers(nil, "one_handed_blade", "thrust")
        host.motion.stop("hero")
    end
    dice_after_cues = { host.roll(6, 20), host.roll(3, 8) }
    t.eq(#dice_after_cues[1], 6)
end

function T.motion_calls_leave_the_dice_stream_alone_b()
    start()
    host.event("probe", { kind = "probe" })
    t.eq({ host.roll(6, 20), host.roll(3, 8) }, dice_after_cues,
        "the dice after motion calls differ from the dice without them")
end

-- The choreography: one attack through the rules with every die showing `face`, then
-- scripts/motions.lua reads the feed. Returns the attack option made.
local function strike(attacker, target, face)
    H.activate(attacker)
    local chosen
    for _, option in ipairs(require("rules").legal_actions(attacker)) do
        if option.kind == "attack" and option.target == target then chosen = option break end
    end
    t.ok(chosen, "no attack on " .. target .. " is legal")
    H.constant(face)
    local ok, why = require("rules").apply(attacker, chosen)
    H.restore()
    t.ok(ok, "the attack was refused: " .. tostring(why))
    return chosen
end

function T.one_attack_take_allows_multiple_evasions_timed_to_its_actual_release()
    start()
    local sword = "one_handed_blade"
    local blow = t.ok(host.motion.info(sword, "strike_right_to_left", 0))
    local seen, kinds, count = {}, {}, 0
    for seq = 1, 24 do
        local answer = t.ok(motions.defence_choices(seq, blow, sword, false)[1])
        local facts = t.ok(host.motion.info(sword, answer.move, answer.variation))
        t.eq(answer.delay_ms, math.max(0, blow.release_ms - facts.release_ms))
        kinds[facts.defence] = true
        local key = answer.move .. "-" .. tostring(answer.variation)
        if not seen[key] then seen[key], count = true, count + 1 end
    end
    t.ok(kinds.parry and kinds.dodge)
    t.ok(count >= 3, "fixed attack always received the same response")
end

-- A partial motion pack or a reload can leave an unmarked defence as
-- the last take in a bag. Refill from timed takes instead of losing the cue.
function T.an_unmarked_last_take_does_not_permanently_disable_a_defence()
    start()
    local info = host.motion.info
    local choices = motions.defence_choices
    local parry = t.ok(info("one_handed_blade", "parry"))
    t.ok(parry.takes > 1)
    ecs.set_resource("battle.motions", { seq = 0, cheered = false, history = {
        goblin = { [parry.clip] = { seq = 0, uses = 1, takes = parry.takes, take = 0, remaining = { 1 } } },
    } })
    motions.defence_choices = function() return { { move = "parry" } } end
    host.motion.info = function(class, move, variation)
        local facts = info(class, move, variation)
        if facts and move == "parry" and variation == 1 then facts.release_ms = nil end
        return facts
    end
    host.event("attack_roll", { attacker = "hero", target = "goblin", attack = "scimitar", hit = false })
    local ok, why = pcall(motions.tick)
    host.motion.info, motions.defence_choices = info, choices
    t.ok(ok, why)
    local cues = cues_of("attack_roll")
    local blow = t.ok(cue_for(cues, "hero"))
    local reply = t.ok(cue_for(cues, "goblin"), "the defence never refilled")
    t.ok(reply.variation ~= 1)
    t.eq(reply.delay_ms, math.max(0, blow.release_ms - reply.release_ms))
end

function T.a_miss_cues_the_blow_and_an_answer_timed_to_it()
    start({ { id = "goblin", kind = "goblin", col = 5, row = 4 } })
    local made = strike("hero", "goblin", 2)
    motions.tick()
    local cues, event = cues_of("attack_roll")
    t.eq(event.payload.hit, false)
    local blow = t.ok(cue_for(cues, "hero"), "the attacker has no cue")
    t.ok(blow.weapon_class, "the hero's weapon has no class: " .. tostring(made.weapon))
    t.eq(blow.weapon_class, host.motion.weapon_class("hero", made.weapon))
    t.eq(blow.target, "goblin")
    t.eq(blow.delay_ms, 0)
    t.ok(blow.release_ms and blow.release_ms > 0, "the blow has a release")
    local answer = t.ok(cue_for(cues, "goblin"), "the defender has no answer")
    local kind = host.motion.info(answer.weapon_class, answer.move).defence
    t.ok(kind == "parry" or kind == "dodge", "the answer is a defence: " .. tostring(answer.move))
    -- The defence's peak meets the blow's release (or starts at once when it cannot be earlier).
    local meets = answer.delay_ms + (answer.release_ms or 0)
    t.ok(answer.delay_ms == 0 or math.abs(meets - blow.release_ms) <= 2,
        "the answer peaks at " .. meets .. " ms, the blow lands at " .. blow.release_ms .. " ms")
    -- A second pass cues nothing more.
    motions.tick()
    t.eq(#cues_of("attack_roll"), #cues)
end

function T.a_hit_cues_the_blow_and_a_flinch_and_a_drop_cues_the_fall()
    start({ { id = "goblin", kind = "goblin", col = 5, row = 4 } })
    H.patch("goblin", "health", { hp = 200, max = 200 })
    strike("hero", "goblin", 15)
    motions.tick()
    local cues = cues_of("attack_roll")
    t.ok(cue_for(cues, "hero"), "the attacker has no cue")
    t.eq(cue_for(cues, "goblin"), nil, "a creature that is hit does not answer")
    local hurt = t.ok(cue_for(cues_of("damage"), "goblin"), "the target does not flinch")
    t.eq(host.motion.info(nil, hurt.move).kind, "reaction")
    H.patch("goblin", "health", { hp = 1, max = 7 })
    strike("hero", "goblin", 15)
    motions.tick()
    local fall = t.ok(cue_for(cues_of("damage"), "goblin"), "the target does not fall")
    t.eq(host.motion.info(nil, fall.move).kind, "down")
end

function T.quadrupeds_keep_their_own_animation_across_attack_reaction_fall_and_victory()
    start({ { id = "fang", kind = "wolf", col = 5, row = 4 } })
    strike("fang", "hero", 2)
    motions.tick()
    t.eq(cue_for(cues_of("attack_roll"), "fang"), nil)
    strike("hero", "fang", 2)
    motions.tick()
    local cues = cues_of("attack_roll")
    t.ok(cue_for(cues, "hero"))
    t.eq(cue_for(cues, "fang"), nil)
    for _, hp in ipairs({ 4, 0 }) do
        host.event("damage", { source = "hero", target = "fang", total = 4, hp_before = hp + 4, hp_after = hp })
        motions.tick()
        t.eq(cue_for(cues_of("damage"), "fang"), nil)
    end
    host.event("stand", { who = "fang" })
    ecs.set_resource("battle.state", { phase = "ended", winner = "enemies", reason = "heroes_defeated" })
    motions.tick()
    t.eq(newest().payload.motions, nil)
end

function T.the_winners_cheer_once_when_the_battle_ends()
    start({ { id = "goblin", kind = "goblin", col = 5, row = 4 } })
    host.event("probe", { kind = "probe" })
    ecs.set_resource("battle.state", { phase = "ended", winner = "heroes", reason = "enemies_defeated" })
    motions.tick()
    local cues = newest().payload.motions
    t.eq(#cues, 1)
    t.eq(cues[1].actor, "hero")
    t.eq(cues[1].move, "victory")
    motions.tick()
    t.eq(#newest().payload.motions, 1, "the winners cheered twice")
end

-- TODO(DEV-12): a saved motions.lua is reloaded mid-battle and its next cue follows the new table.
function T.a_close_area_blast_uses_a_ground_cast_when_available()
    start()
    host.event("spell_cast", { caster = "hero", spell = "thunderwave", targets = { "goblin" } })
    motions.tick()
    local cue = t.ok(cue_for(cues_of("spell_cast"), "hero"))
    t.eq(cue.target, "goblin")
    if host.motion.info(host.motion.weapon_class("hero"), "spell_ground_slam") then
        t.eq(cue.move, "spell_ground_slam")
    end
end

function T.concentration_chants_and_standing_uses_a_recovery()
    start()
    host.event("spell_cast", { caster = "hero", spell = "bless", targets = { "hero" } })
    motions.tick()
    local cue = t.ok(cue_for(cues_of("spell_cast"), "hero"))
    local class = host.motion.weapon_class("hero")
    if host.motion.info(class, "spell_chant") then
        t.eq(cue.move, "spell_chant")
    else
        t.ok(cue.move == "spell_prayer_open" or cue.move == "spell_whisper_release"
            or cue.move == "spell_long_channel", cue.move)
    end
    t.eq(cue.target, nil)
    host.event("stand", { who = "hero" })
    motions.tick()
    local rise = t.ok(cue_for(cues_of("stand"), "hero"))
    t.ok(rise.move == "get_up_from_back" or rise.move == "get_up_from_front")
end

-- Equal feed spacing must not pin a multiattack to one move. Repeated
-- cue names may also share a clip (for example bow_shot and loose).
function T.multiattack_rotates_compatible_clips_even_with_fixed_event_spacing()
    start()
    for _, action in ipairs({
        { weapon = "javelin", moves = 3, distinct = 4 },
        { weapon = "shortbow", ranged = true, moves = 1, distinct = 4 },
        { weapon = "greatsword", moves = 3, distinct = 4 },
    }) do
        local names, clips, moves, distinct = {}, {}, 0, 0
        for i = 1, 4 do
            host.event("attack_roll", { attacker = "hero", target = "goblin",
                attack = action.weapon, ranged = action.ranged, hit = true })
            for _ = 1, 4 do host.event("roll_detail", {}) end
            motions.tick()
            local cue = t.ok(cue_for(cues_of("attack_roll"), "hero"))
            if not names[cue.move] then names[cue.move], moves = true, moves + 1 end
            if not clips[cue.clip] then clips[cue.clip], distinct = true, distinct + 1 end
            if action.ranged then t.eq(cue.weapon_class, "bow") end
        end
        t.ok(moves >= action.moves, action.weapon .. " repeated the same move")
        t.eq(distinct, action.distinct, action.weapon .. " repeated a take early")
    end
end

function T.same_tick_hits_change_shoulders_and_do_not_replay_the_same_clip()
    start()
    for _ = 1, 3 do
        host.event("damage", { target = "goblin", source = "hero", total = 2,
            hp_before = 20, hp_after = 18, max = 20 })
    end
    motions.tick()
    local seen, count = {}, 0
    for _, event in ipairs(ecs.get_resource("battle.feed")) do
        if event.name == "damage" then
            local hurt = t.ok(cue_for(event.payload.motions, "goblin"))
            t.ok(not seen[hurt.move], "repeated shoulder")
            seen[hurt.move], count = true, count + 1
        end
    end
    t.eq(count, 3)
end

-- Use arbitrary party ids and change equipment in the same battle. Check
-- exact files, even when several move names refer to one recording.
local function player_run(seed, actor)
    H.start({ heroes = { { id = actor, col = 4, row = 4 } },
        monsters = { { id = "visitor", kind = "goblin", col = 5, row = 4 } } })
    ecs.set_resource("battle.config", { seed = seed })
    local clips, moves, first, seen = {}, {}, {}, {}
    for i = 1, 28 do
        local ranged = i > 16
        host.event("attack_roll", { attacker = actor, target = "visitor",
            attack = ranged and "shortbow" or "javelin", ranged = ranged, hit = i % 2 == 0 })
        motions.tick()
        local cues = cues_of("attack_roll")
        local cue = t.ok(cue_for(cues, actor))
        t.ok(cue.clip ~= "overhead_strike-v2", "rejected take returned")
        t.ok(cue.clip ~= clips[i - 1], "repeated a take at refill")
        if not ranged then
            if i % 4 == 1 then seen = {} end
            t.ok(not seen[cue.move] and cue.move ~= moves[i - 1], "early move repeat")
            seen[cue.move] = true
            if i <= 4 then first[i] = cue.move end
        else
            t.eq(cue.weapon_class, "bow")
        end
        local answer = cue_for(cues, "visitor")
        if answer then
            t.eq(answer.delay_ms, math.max(0, cue.release_ms - answer.release_ms))
        end
        clips[i], moves[i] = cue.clip, cue.move
    end
    local changed = false
    for i = 5, 16 do
        if moves[i] ~= first[(i - 1) % 4 + 1] then changed = true end
    end
    t.ok(changed, "replayed a fixed four-move cycle")
    return table.concat(clips, "|")
end

local original, dice
function T.runtime_shuffle_a()
    original = player_run(54321, "guest-581")
    dice = host.roll(5, 20)
end
function T.runtime_shuffle_b()
    t.eq(player_run(54321, "guest-581"), original, "replay drift")
end
function T.runtime_shuffle_c()
    t.ok(player_run(54322, "guest-581") ~= original, "ignored the seed")
end
function T.runtime_shuffle_d()
    t.ok(player_run(54321, "guest-215") ~= original, "ignored the actor")
end
function T.runtime_shuffle_e()
    t.eq(host.roll(5, 20), dice, "presentation consumed rules dice")
end

return T
