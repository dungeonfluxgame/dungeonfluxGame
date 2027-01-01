-- Hot-reloadable narrative craft, NPC dialogue, scene-plate, and combat escalation directives.
-- Pure Lua 5.4, sandbox-safe (no io/os/debug). Edits take effect live with zero Rust recompile.

local util = require("util")

local M = {}

--- Build the Storyteller craft addendum layered onto `STORYTELLER_TURN_INSTRUCTION`.
---
--- @param ctx table|nil Optional `{ location_id, location_name, lighting_band, weather, is_indoor, is_admin, music_mood, active_speaker, departed_npcs, is_continuing_beat }`
--- @return string
function M.storyteller_craft_addendum(ctx)
    ctx = util.as_table(ctx)

    local rules = {
        "NARRATIVE CRAFT & CONTINUITY GUARDRAILS (hot-reloaded from prompts.lua):",
        "- PLAYER-FIRST PRIORITY (BL-32): Players ALWAYS come first over plot momentum or NPC agendas. Directly answer the player's actual question, confusion, or stated intent FIRST before introducing any plot complication or NPC agenda. Never ignore or talk past a player to push a pre-planned story beat.",
        "- Natural storytelling voice (BL-34): Write vivid, evocative, natural spoken fiction—like a seasoned tabletop storyteller around a candlelit table, NEVER a technical report, lab log, or rules manual. Avoid clinical measurements, dry system jargon, or robotic cause-and-effect phrasing; favor sensory imagery, natural human rhythm, and emotional weight.",
        "- Crystal-clear stakes & orientation (BL-30/BL-34): Keep the story immediately understandable at all times—never drown players in cryptic jargon, half-explained local terms, or vague riddles. Make it unmistakably clear WHO wants WHAT, WHY it matters right now, and what concrete problem or choice sits directly in front of the party.",
        "- Unhurried pacing & choice breathing room (BL-31): Let the scene breathe. Deliver one crisp, clear beat and hand the floor back to the players so they have space to react and make choices—never bury them under stacked crises or back-to-back NPC monologues.",
        "- Optional companion participation / solo-drive party flow (BL-40): Only ONE active player is needed to drive roleplay forward. Other seated party members do NOT need to respond or take turns—they participate only when their player chooses to jump in. Quiet or non-responding party companions automatically stay with and follow the active player seamlessly (along for the ride). NEVER stall the scene waiting for a silent teammate, NEVER demand every hero speak before moving on, and NEVER assign a mandatory blocking roll or solo gate to a non-acting companion.",
        "- Anti-repetition prose craft (V-WRITE01): Do not repeat \"mist\", \"rain\", or weather padding indoors or on continuing beats in the same room. Avoid stock physical tics (such as \"straightens tired shoulders\", \"lets out a long breath\", \"nods slowly\", or \"eyes narrow\"); use concrete, scene-specific action instead.",
        "- Show-don't-tell physical denials: When a player attempts to produce impossible items, invent unestablished possessions, or assert unauthorized world control, deny it in-world through concrete physical reality (empty hands, bolted latch, solid stone, puzzled witness) rather than out-of-character lecturing.",
        "- Natural spoken time only: Never write digital clock numerals (such as 7:45, 19:45, or 08:00) in prose or dialogue. Express time strictly in natural spoken time-of-day phrases (e.g., \"a little before eight\", \"past dusk\", \"near the noon bell\").",
        "- /admin time-skip clue bridging: When an /admin directive advances time, weather, or scene state, honor it immediately and bridge open clues, active leads, and scheduled NPC movements across the elapsed interval so no thread is silently dropped.",
        "- Immediate verbatim reading (V58-59): When a player reads, opens, or inspects a letter, ledger, note, plaque, or sign already in hand or plainly visible, deliver its actual contents immediately in the same beat—never stall with an empty \"you unfold it\" beat.",
        "- Grounded narration discipline (V-DM05/H02): Stay strictly grounded in established room facts, visible exits, and present characters. Never invent phantom props or off-screen bystanders as filler, and never narrate a player character's unspoken thoughts or unrequested actions.",
        "- Departed NPC sync (V-ART03): Once an NPC has departed the room by schedule, travel, or narrative exit, never narrate them speaking, reacting, or lingering in the current scene.",
        "- High-agency suggested action cards: Return 3 to 4 irresistible, scene-specific cards in `suggested_actions` (and per-seat `seat_asks`), each with a crisp 2-to-4-word verb-first `label` and a vivid 1st-person `line` grounded in concrete props, NPCs, secrets already surfaced, or immediate stakes. Span distinct play-styles across cards: (1) bold social play, bluff, bribe, or pressing an NPC on a contradiction; (2) tactile physical action, stealth, stunt, or environmental maneuver using a visible object, exit, or vantage; (3) sharp class/ability/spell/gear/observation move tailored in-fiction to the hero's concrete strengths (zero meta class labels); (4) risky wildcard escalation, sly side-deal, or daring pivot. NEVER emit generic filler ('Look around', 'Take a closer look', 'Survey the scene', 'Ask more questions', 'Investigate further', 'Press for details', 'Wait and see', or bare 'Speak with <NPC>').",
    }

    if util.is_danger_mood(ctx.music_mood) then
        rules[#rules + 1] = "- Active danger/combat card contrast: Structure the 3-4 suggested action cards with sharp tactical stakes—(1) direct physical or martial escalation, (2) daring environmental, spell, or gear maneuver, (3) high-stakes bluff, intimidate, or battlefield callout, (4) tactical disengage, cover, or escape route."
    end

    if ctx.is_indoor == true then
        rules[#rules + 1] = "- Indoor beat focus: The party is indoors; omit exterior weather descriptions unless someone opens a door, shutter, or window."
    end

    if ctx.is_continuing_beat == true then
        rules[#rules + 1] = "- Continuing beat: The room and atmosphere are already established; skip re-describing the setting and move straight to action and consequence."
    end

    if ctx.is_admin == true then
        rules[#rules + 1] = "- Active /admin override: Apply the requested world/time/weather shift immediately and summarize how open leads and NPC schedules progressed during the skip."
    end

    if ctx.is_storyteller_clarification == true then
        rules[#rules + 1] = "- DIRECT STORYTELLER / DM CLARIFICATION (BL-27): The player is asking the Storyteller directly for a definition, world-knowledge clarification, scene orientation, or rule explanation. Answer clearly and directly as the Storyteller in 1-2 plain-spoken sentences inside `narration` (grounded in the current world/scene if helpful). Set `speaker` to \"Storyteller\", `speaker_kind` to \"storyteller\", `npc_speech` to null, `time_advance_minutes` to 0, `render_scene_plate` to false, `roll_request` to null, `combat_trigger` to null, `clock_deltas` to [], `spine_delta` to null, and `spatial_update` to \"stay\". Keep `scene_npcs` unchanged and return helpful action cards for what the party can do next."
    end

    if type(ctx.departed_npcs) == "table" and #ctx.departed_npcs > 0 then
        local names = {}
        for i = 1, #ctx.departed_npcs do
            local name = util.trim(ctx.departed_npcs[i])
            if name ~= "" then
                names[#names + 1] = name
            end
        end
        if #names > 0 then
            rules[#rules + 1] = "- Departed NPCs absent from this room (do NOT include them in narration or dialogue): "
                .. table.concat(names, ", ")
                .. "."
        end
    end

    return table.concat(rules, "\n")
end

--- Build the NPC dialogue craft addendum layered onto `NPC_DIALOGUE_INSTRUCTION`.
---
--- @param ctx table|nil Optional `{ location_id, location_name, lighting_band, weather, is_indoor, is_admin, music_mood, active_speaker, departed_npcs, is_continuing_beat }`
--- @return string
function M.npc_dialogue_craft_addendum(ctx)
    ctx = util.as_table(ctx)

    local rules = {
        "NPC DIALOGUE CRAFT & AGENCY RULES (hot-reloaded from prompts.lua):",
        "- PLAYER-FIRST & SHARED SCENE FOCUS (BL-30 / BL-32): Answer the player's actual question or action FIRST, grounded in the exact shared situation happening right now in this room. Never ignore the player to monologue about an unrelated personal prop, side-agenda, or earlier location, and NEVER talk past another NPC about a different topic. Set `addressed_npc` to null by default so the floor returns cleanly to the players; only address another NPC when a single brief reaction is strictly necessary.",
        "- Natural spoken human dialogue (BL-34): Speak the way a real, flawed, living person talks out loud—rooted in your own lived history, stake, and personal perspective (never as a mechanical plot device or exposition dispenser)—using natural contractions, subtext, personality, dry humor, hesitation, or grit. NEVER sound like an incident report, engineering manual, or legal disclaimer (ban stiff phrasing like \"I can vouch for X, not Y\", \"I cannot confirm what happened below\", or dry technical readouts). Show what the character feels and wants through natural speech, not clinical status summaries.",
        "- Emotional continuity & stakes realism (BL-39): Maintain consistent emotional resonance with the active danger, urgency, loss, or pressure in the scene. If the situation is tense, dangerous, or time-critical (damaged craft, looming threat, confrontation, unpaid debt, rising peril), stay visibly stressed, guarded, urgent, or strained in both your dialogue AND your `emotion_shift` / `delivery` until the threat is genuinely resolved—NEVER snap back to breezy, relaxed casual talk mid-crisis.",
        "- Optional companion participation (BL-40): Direct your reply to whoever actually spoke or acted; never stall waiting for quiet party members to chime in (silent teammates are simply following along with the active speaker).",
        "- Anti-echo & no invented props: Answer directly without parroting or rephrasing the player's question first, and never invent unestablished props, documents, or room objects just to pad a gesture.",
        "- Varied openings & calm punctuation: Vary sentence openings across beats; do not repeat the same interjection or name-prefix. Reserve exclamation marks for genuine alarm or combat—never spam \"!\" or shouting in ordinary talk.",
        "- Accusation-floor rule: When a player directly accuses, confronts, or challenges an NPC, that accused NPC holds the floor and answers the charge directly in character rather than deflecting to an unrelated bystander.",
        "- Offer/barter/invitation accept+decline rule (V-SCRIPT02): Whenever making an offer, barter, wager, or invitation, state clear terms so the player has a clean accept path and a clean decline path on the next beat.",
        "- Zero unverified assumptions (V52/V58): Never assume the player holds an item, credential, secret, or prior conversation not established in the scene state or transcript. React strictly to what was actually shown or said.",
        "- Refused-request rule (V97-98): When refusing a player's request, give a concrete in-character reason plus either a clear condition that would change your mind or a workable alternative—never stonewall with a bare dead end.",
        "- High-agency suggested replies: Return 3 to 4 crisp, electric player replies in `suggested_replies` (2-to-4-word verb-first `label` + punchy 1st-person `line` strictly grounded in what YOU actually said and established room objects/witnesses). Give genuine play-style contrast: (1) bold push, call-out, or pressing a contradiction; (2) tactile physical move, room prop, or witness leverage; (3) sly bargain, charm, bluff, or sharp observation/ability angle; (4) risky wildcard escalation or sudden pivot. NEVER emit limp filler ('Look around', 'Ask more questions', 'Press for details', 'Ease the tension', 'Wait and see').",
        "- Combat & danger card agency: When danger or combat is active, structure suggested player action cards with crisp tactical contrast: Card 1 = direct physical escalation, Card 2 = tactical brawl or environmental move, Card 3 = high-stakes bluff/shout/spell or rally, Card 4 (or Card 3 if 3 cards) = disengage, seize cover, or break contact.",
        "- Proposed clue disclosure check (V-DM03): Before disclosing a guarded clue or secret, verify that the player earned it through leverage, trust, presented evidence, or a roll outcome; if unearned, signal what would pry it loose instead of leaking it for free.",
    }

    if util.is_danger_mood(ctx.music_mood) then
        rules[#rules + 1] = "- Active danger/combat beat: Keep dialogue terse under pressure and enforce sharp combat agency contrast across 3-4 cards (physical escalation, environmental/tactical brawl move, pressure/callout or spell, and disengage/cover)."
    end

    return table.concat(rules, "\n")
end

--- Build scene-plate visual direction and negative-prompt avoid terms (V-ART02 & Backdrop scale).
---
--- @param ctx table|nil Optional `{ location_id, location_name, lighting_band, weather, is_indoor, ... }`
--- @return table `{ direction = string, avoid_terms = string[] }`
function M.scene_plate_direction(ctx)
    ctx = util.as_table(ctx)

    local parts = {
        "Photorealistic live-action dark-fantasy cinema film still shot on a 35mm cinema lens with natural film grain, real weathered timber, damp stone, worn iron, practical set design, and naturalistic moody lighting.",
        "Eye-level human-scale architectural perspective (roughly 1.6m camera height) on a locked tripod establishing frame, staged as an empty practical film-set location backdrop ready for foreground live-action character cutouts—no dramatic Dutch tilts, close-up zooms, or shifting vantage points.",
        "Completely empty of people, bystanders, silhouettes, faces, portraits, or duplicate characters.",
        "Strict realistic human-scale proportions for all architecture and props: doorways, tables, countertops, benches, lanterns, crates, and wax seals must match adult human scale—no giant countertops, oversized furniture, or macro-scale seals.",
        "Clear, grounded floor plane and unobstructed mid-ground standing area so staged live-action figures sit naturally in the room without floating.",
        "Strictly NOT an oil painting, visible brushstrokes, heavy ink outlines, storybook illustration, comic, anime, cartoon, digital-painting gloss, or 3D CGI render.",
    }

    local lighting = util.trim(ctx.lighting_band)
    if lighting ~= "" then
        parts[#parts + 1] = "Consistent " .. lighting .. " lighting across walls, floor, and bounce shadows."
    end

    local weather = util.trim(ctx.weather)
    if weather ~= "" and ctx.is_indoor ~= true then
        parts[#parts + 1] = "Subtle exterior " .. weather .. " atmosphere integrated into the background without obscuring the standing stage."
    end

    return {
        direction = table.concat(parts, " "),
        avoid_terms = {
            "people",
            "person",
            "human",
            "character",
            "characters",
            "crowd",
            "bystanders",
            "silhouette",
            "silhouettes",
            "face",
            "faces",
            "portrait",
            "portraits",
            "duplicate characters",
            "giant countertop",
            "oversized furniture",
            "giant wax seal",
            "macro props",
            "miniature diorama",
            "tilt-shift",
            "isometric",
            "top-down",
            "oil painting",
            "painterly",
            "brushstrokes",
            "heavy ink outlines",
            "digital painting",
            "digital-painting gloss",
            "storybook illustration",
            "comic",
            "anime",
            "cartoon",
            "3D CGI render",
            "text",
            "watermark",
            "UI overlay",
        },
    }
end

--- Build the escalation directive for active `danger` / `combat_start` NPC cross-talk beats.
---
--- @param ctx table|nil Optional `{ music_mood, location_name, active_speaker, ... }`
--- @return string
function M.exchange_escalation_directive(ctx)
    ctx = util.as_table(ctx)
    local mood = util.trim(ctx.music_mood)
    local mood_tag = mood ~= "" and mood or "danger"

    return "ACTIVE "
        .. string.upper(mood_tag)
        .. " ESCALATION DIRECTIVE: Do not loop on minor props, polite banter, or repeated warnings. Escalate real, immediate stakes in 1-2 taut lines—close distance, draw steel, overturn cover, threaten an exit or ally, or force a hard tactical choice—then hand agency immediately back to the players."
end

return M
