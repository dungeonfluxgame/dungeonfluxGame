-- Character expression & talking strip schedule for DungeonFlux.
-- Owns the 14-slot expression schedule, tier priorities, 3 variation prompt cues per mood,
-- and Tier-2 -> Tier-1 fallback map. 100% live-editable with zero Rust recompilation.
-- Pure deterministic Lua 5.4; sandbox-safe (no io/os/debug).

local config = require("config")

local M = {}

--- Chroma-key backdrop & despill parameters for 3-panel expression strip slicing.
--- Live-tunable in Lua without recompiling Rust.
M.backdrop = {
    hex = "#00FF00",
    key_mode = "chroma_green",
    green_dominance_min = 38,
    green_softness = 36,
    despill_strength = 1.0,
}

--- Deterministic Tier-2 -> Tier-1 mood fallback map used while Tier 2 strips are still
--- generating or when an unrecognized mood key is requested.
M.fallbacks = {
    amusement = "joy",
    affection = "joy",
    trust = "joy",
    pride = "joy",
    attraction = "joy",
    curious = "surprise",
    pensive = "sadness",
    disgust = "irritation",
    jealousy = "irritation",
    embarrassment = "fear",
}

--- Canonical 14-slot character expression & talking strip schedule.
--- Tier 1 (6 strips = 18 poses): generated immediately after lock-in with high priority.
--- Tier 2 (8 strips = 24 poses): generated in the background while playing.
M.slots = {
    -- Tier 1 (6 slots)
    {
        key = "talking",
        label = "Talking",
        tier = 1,
        fallback_key = "joy",
        cues = {
            "calm open-mouth mid-sentence speaking pose, relaxed upright stance, "
                .. "one hand raised slightly at waist height in an inviting conversational gesture",
            "emphatic speaking pose with lifted eyebrows and animated expression, "
                .. "leaning slightly forward, open-palm hand gesture emphasizing a point",
            "intense accented speaking beat with focused gaze and determined mouth shape, "
                .. "weight shifted onto front foot, decisive pointing or clenched-fist gesture",
        },
    },
    {
        key = "joy",
        label = "Joy",
        tier = 1,
        fallback_key = "joy",
        cues = {
            "warm bright smile with crinkling eyes, relaxed natural contrapposto stance with "
                .. "weight shifted onto one hip and one hand resting lightly on the belt",
            "beaming celebratory grin with raised chin, "
                .. "one hand lifted in an enthusiastic wave or triumphant gesture, buoyant stance",
            "radiant full-hearted laugh with head tilted slightly back, "
                .. "open arms and lively forward step full of energy",
        },
    },
    {
        key = "irritation",
        label = "Irritation",
        tier = 1,
        fallback_key = "joy",
        cues = {
            "tight-lipped frown with furrowed brow, arms crossed firmly over the chest, "
                .. "weight shifted onto one hip in impatient annoyance",
            "sharp scowl with narrowed eyes, "
                .. "one hand raised to rub the bridge of the nose or temple, "
                .. "tense squared shoulders",
            "exasperated glare with clenched jaw, hands planted firmly on hips, "
                .. "rigid forward-leaning posture",
        },
    },
    {
        key = "fear",
        label = "Fear",
        tier = 1,
        fallback_key = "joy",
        cues = {
            "wide uneasy eyes and parted lips, shoulders drawn inward, "
                .. "hands raised defensively near the torso, weight shifted back",
            "startled tense recoil with raised brows, leaning away on the back foot, "
                .. "arms guarded across the chest in high alert",
            "anxious huddled stance with darting glance to the side, "
                .. "knees slightly bent ready to bolt, clenched fingers held close",
        },
    },
    {
        key = "sadness",
        label = "Sadness",
        tier = 1,
        fallback_key = "joy",
        cues = {
            "downcast misty eyes and gentle sighing mouth, slightly slumped shoulders, "
                .. "hands clasped low in front",
            "melancholic distant gaze with tilted head, "
                .. "one hand resting thoughtfully over the heart or opposite arm, "
                .. "quiet heavy posture",
            "deep sorrowful expression with lowered brow, arms hanging loosely at sides, "
                .. "subdued inward-turned stance",
        },
    },
    {
        key = "surprise",
        label = "Surprise",
        tier = 1,
        fallback_key = "joy",
        cues = {
            "wide-eyed look of sudden realization with raised eyebrows and parted mouth, "
                .. "slight backward step, hands lifted halfway",
            "astonished gasp with open palms raised near shoulder height, "
                .. "upright alert torso, heels braced",
            "startled double-take with head turned slightly and brows arched high, "
                .. "one hand pressed lightly to the chest",
        },
    },

    -- Tier 2 (8 slots)
    {
        key = "trust",
        label = "Trust",
        tier = 2,
        fallback_key = "joy",
        cues = {
            "steady warm eye contact and reassuring soft smile, relaxed three-quarter "
                .. "contrapposto stance with one hand resting naturally on the belt or hip",
            "calm dependable nod with relaxed brow, slight lean forward in attentive "
                .. "conversation, natural asymmetrical stance with one hand gesturing lightly",
            "welcoming open-armed gesture with gentle confident expression, "
                .. "leaning slightly forward in attentive solidarity",
        },
    },
    {
        key = "pride",
        label = "Pride",
        tier = 2,
        fallback_key = "joy",
        cues = {
            "composed triumphant smirk with chin lifted high, chest out, "
                .. "hands resting confidently on hips",
            "regal self-assured gaze with raised brow, "
                .. "arms folded with effortless authority, tall grounded stance",
            "boastful victorious grin, one thumb hooked into the belt or hand gesturing "
                .. "proudly toward self, broad heroic posture",
        },
    },
    {
        key = "amusement",
        label = "Amusement",
        tier = 2,
        fallback_key = "joy",
        cues = {
            "playful lopsided smirk with sparkling eyes, head tilted slightly, "
                .. "one hand resting casually at the waist",
            "suppressed chuckle with hand half-raised near the mouth, "
                .. "relaxed leaning stance, shoulders lifted in mirth",
            "delighted carefree grin with eyebrows playfully arched, "
                .. "open gesturing hands enjoying a good joke",
        },
    },
    {
        key = "attraction",
        label = "Attraction",
        tier = 2,
        fallback_key = "joy",
        cues = {
            "soft charmed smile with warm attentive gaze, head inclined gently to one side, "
                .. "relaxed graceful posture",
            "flirtatious coy glance with subtle blush and slight smirk, "
                .. "one hand touching collar or hair lightly, poised stance",
            "captivated admiring expression with bright eyes, "
                .. "leaning slightly forward with open inviting body language",
        },
    },
    {
        key = "disgust",
        label = "Disgust",
        tier = 2,
        fallback_key = "irritation",
        cues = {
            "wrinkled nose and curled upper lip, head pulled back slightly, "
                .. "one hand raised palm-out in distaste",
            "skeptical grimace with squinted eyes, torso angled away, "
                .. "arms folded tightly to keep distance",
            "visceral recoil with grimacing mouth and furrowed brow, "
                .. "stepping half a pace back with both hands held clear",
        },
    },
    {
        key = "embarrassment",
        label = "Embarrassment",
        tier = 2,
        fallback_key = "fear",
        cues = {
            "flustered sheepish smile with averted eyes, "
                .. "one hand rubbing the back of the neck awkwardly, hunched shoulders",
            "blushing chagrined expression with tight lips, "
                .. "arms hugged close and feet turned slightly inward",
            "awkward flustered grimace with wide uneasy eyes, "
                .. "both hands raised defensively in a hurried apologetic gesture",
        },
    },
    {
        key = "affection",
        label = "Affection",
        tier = 2,
        fallback_key = "joy",
        cues = {
            "tender gentle smile with soft fond eyes, head tilted warmly, "
                .. "hands clasped comfortably near the heart",
            "caring reassuring expression with relaxed brows, "
                .. "one hand extended softly in a comforting gesture, warm leaning stance",
            "deeply devoted glowing smile, open welcoming shoulders, "
                .. "relaxed affectionate posture full of warmth",
        },
    },
    {
        key = "jealousy",
        label = "Jealousy",
        tier = 2,
        fallback_key = "irritation",
        cues = {
            "guarded side-long glare with narrowed eyes and tight mouth, "
                .. "arms crossed defensively, stiff angled posture",
            "envious brooding scowl with furrowed brow, chin tucked slightly, "
                .. "one hand clenched at the side",
            "begrudging tense expression with watchful sidelong stare, "
                .. "weight shifted back on one heel, rigid shoulders",
        },
    },
}

--- Return the deterministic Tier-2 -> Tier-1 fallback mood key for any emotion key.
function M.fallback_for(key)
    if type(key) == "string" then
        local lower = string.lower(key)
        if type(M.fallbacks[lower]) == "string" and M.fallbacks[lower] ~= "" then
            return M.fallbacks[lower]
        end
    end
    return config.default_emotion or "joy"
end

--- Return the full 14-slot expression & talking strip schedule for Rust (`ExpressionSchedulePlan`).
---
--- @return table `{ slots = { { key, label, tier, cues = { c1, c2, c3 }, fallback_key }, ... } }`
function M.plan_expressions()
    local slots = {}
    for i = 1, #M.slots do
        local src = M.slots[i]
        local fallback = src.fallback_key
        if type(fallback) ~= "string" or fallback == "" then
            fallback = M.fallback_for(src.key)
        end
        slots[i] = {
            key = src.key,
            label = src.label,
            tier = src.tier,
            cues = {
                src.cues[1],
                src.cues[2],
                src.cues[3],
            },
            fallback_key = fallback,
        }
    end
    return { slots = slots }
end

return M
