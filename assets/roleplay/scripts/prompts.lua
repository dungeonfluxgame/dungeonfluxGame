-- Hot-reloadable narrative craft, NPC dialogue, scene-plate, and combat escalation directives.
-- Pure Lua 5.4, sandbox-safe (no io/os/debug). Edits take effect live with zero Rust recompile.

local M = {}

local function trim(value)
    if type(value) ~= "string" then
        return ""
    end
    return (string.gsub(value, "^%s*(.-)%s*$", "%1"))
end

local function is_danger_mood(mood)
    if type(mood) ~= "string" then
        return false
    end
    local lower = string.lower(trim(mood))
    return lower == "danger" or lower == "combat_start"
end

--- Build the Storyteller craft addendum layered onto `STORYTELLER_TURN_INSTRUCTION`.
---
--- @param ctx table|nil Optional `{ location_id, location_name, lighting_band, weather, is_indoor, is_admin, music_mood, active_speaker, departed_npcs, is_continuing_beat }`
--- @return string
function M.storyteller_craft_addendum(ctx)
    ctx = type(ctx) == "table" and ctx or {}

    local rules = {
        "NARRATIVE CRAFT & CONTINUITY GUARDRAILS (hot-reloaded from prompts.lua):",
        "- Anti-repetition prose craft (V-WRITE01): Do not repeat \"mist\", \"rain\", or weather padding indoors or on continuing beats in the same room. Avoid stock physical tics (such as \"straightens tired shoulders\", \"lets out a long breath\", \"nods slowly\", or \"eyes narrow\"); use concrete, scene-specific action instead.",
        "- Show-don't-tell physical denials: When a player attempts to produce impossible items, invent unestablished possessions, or assert unauthorized world control, deny it in-world through concrete physical reality (empty hands, bolted latch, solid stone, puzzled witness) rather than out-of-character lecturing.",
        "- Natural spoken time only: Never write digital clock numerals (such as 7:45, 19:45, or 08:00) in prose or dialogue. Express time strictly in natural spoken time-of-day phrases (e.g., \"a little before eight\", \"past dusk\", \"near the noon bell\").",
        "- /admin time-skip clue bridging: When an /admin directive advances time, weather, or scene state, honor it immediately and bridge open clues, active leads, and scheduled NPC movements across the elapsed interval so no thread is silently dropped.",
        "- Immediate verbatim reading (V58-59): When a player reads, opens, or inspects a letter, ledger, note, plaque, or sign already in hand or plainly visible, deliver its actual contents immediately in the same beat—never stall with an empty \"you unfold it\" beat.",
        "- Grounded narration discipline (V-DM05/H02): Stay strictly grounded in established room facts, visible exits, and present characters. Never invent phantom props or off-screen bystanders as filler, and never narrate a player character's unspoken thoughts or unrequested actions.",
        "- Departed NPC sync (V-ART03): Once an NPC has departed the room by schedule, travel, or narrative exit, never narrate them speaking, reacting, or lingering in the current scene.",
    }

    if ctx.is_indoor == true then
        rules[#rules + 1] = "- Indoor beat focus: The party is indoors; omit exterior weather descriptions unless someone opens a door, shutter, or window."
    end

    if ctx.is_continuing_beat == true then
        rules[#rules + 1] = "- Continuing beat: The room and atmosphere are already established; skip re-describing the setting and move straight to action and consequence."
    end

    if ctx.is_admin == true then
        rules[#rules + 1] = "- Active /admin override: Apply the requested world/time/weather shift immediately and summarize how open leads and NPC schedules progressed during the skip."
    end

    if type(ctx.departed_npcs) == "table" and #ctx.departed_npcs > 0 then
        local names = {}
        for i = 1, #ctx.departed_npcs do
            local name = trim(ctx.departed_npcs[i])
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
    ctx = type(ctx) == "table" and ctx or {}

    local rules = {
        "NPC DIALOGUE CRAFT & AGENCY RULES (hot-reloaded from prompts.lua):",
        "- Anti-echo & no invented props: Answer directly without parroting or rephrasing the player's question first, and never invent unestablished props, documents, or room objects just to pad a gesture.",
        "- Varied openings & calm punctuation: Vary sentence openings across beats; do not repeat the same interjection or name-prefix. Reserve exclamation marks for genuine alarm or combat—never spam \"!\" or shouting in ordinary talk.",
        "- Accusation-floor rule: When a player directly accuses, confronts, or challenges an NPC, that accused NPC holds the floor and answers the charge directly in character rather than deflecting to an unrelated bystander.",
        "- Offer/barter/invitation accept+decline rule (V-SCRIPT02): Whenever making an offer, barter, wager, or invitation, state clear terms so the player has a clean accept path and a clean decline path on the next beat.",
        "- Zero unverified assumptions (V52/V58): Never assume the player holds an item, credential, secret, or prior conversation not established in the scene state or transcript. React strictly to what was actually shown or said.",
        "- Refused-request rule (V97-98): When refusing a player's request, give a concrete in-character reason plus either a clear condition that would change your mind or a workable alternative—never stonewall with a bare dead end.",
        "- Combat & danger card agency: When danger or combat is active, structure suggested player action cards with crisp tactical contrast: Card 1 = direct physical escalation, Card 2 = tactical brawl or environmental move, Card 3 = disengage, fall back, or break contact.",
        "- Proposed clue disclosure check (V-DM03): Before disclosing a guarded clue or secret, verify that the player earned it through leverage, trust, presented evidence, or a roll outcome; if unearned, signal what would pry it loose instead of leaking it for free.",
    }

    if is_danger_mood(ctx.music_mood) then
        rules[#rules + 1] = "- Active danger/combat beat: Keep dialogue terse under pressure and enforce the 3-card combat agency split (1: physical escalation, 2: tactical brawl move, 3: disengage)."
    end

    return table.concat(rules, "\n")
end

--- Build scene-plate visual direction and negative-prompt avoid terms (V-ART02 & Backdrop scale).
---
--- @param ctx table|nil Optional `{ location_id, location_name, lighting_band, weather, is_indoor, ... }`
--- @return table `{ direction = string, avoid_terms = string[] }`
function M.scene_plate_direction(ctx)
    ctx = type(ctx) == "table" and ctx or {}

    local parts = {
        "Eye-level human-scale architectural perspective (roughly 1.6m camera height) framed as an empty theatrical stage plate ready for foreground character cutouts.",
        "Completely empty of people, bystanders, silhouettes, faces, portraits, or duplicate characters.",
        "Strict realistic human-scale proportions for all architecture and props: doorways, tables, countertops, benches, lanterns, crates, and wax seals must match adult human scale—no giant countertops, oversized furniture, or macro-scale seals.",
        "Clear, grounded floor plane and unobstructed mid-ground standing area so staged figures sit naturally in the room without floating.",
    }

    local lighting = trim(ctx.lighting_band)
    if lighting ~= "" then
        parts[#parts + 1] = "Consistent " .. lighting .. " lighting across walls, floor, and bounce shadows."
    end

    local weather = trim(ctx.weather)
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
    ctx = type(ctx) == "table" and ctx or {}
    local mood = trim(ctx.music_mood)
    local mood_tag = mood ~= "" and mood or "danger"

    return "ACTIVE "
        .. string.upper(mood_tag)
        .. " ESCALATION DIRECTIVE: Do not loop on minor props, polite banter, or repeated warnings. Escalate real, immediate stakes in 1-2 taut lines—close distance, draw steel, overturn cover, threaten an exit or ally, or force a hard tactical choice—then hand agency immediately back to the players."
end

return M
