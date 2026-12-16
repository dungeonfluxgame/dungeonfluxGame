//! Closed Tier 1 / Tier 2 expression schedule keys, posture cues, and deterministic mood fallback.

use df_imagery::expression_strip::STRIP_VARIATIONS;

use crate::state::AppState;

/// Dedicated speaking-variation strip key (3 talking poses).
pub const EXPRESSION_TALKING_KEY: &str = "talking";

/// On-demand light-damage strip key (3 bruised/scuffed full-body poses, generated lazily).
pub const EXPRESSION_DAMAGE_LIGHT_KEY: &str = "damage_light";

/// On-demand heavy-damage strip key (3 heavily battered full-body poses, generated lazily).
pub const EXPRESSION_DAMAGE_HEAVY_KEY: &str = "damage_heavy";

/// Tier 1 expression keys generated immediately post-lock (high priority).
pub const TIER_1_KEYS: [&str; 6] = [
    EXPRESSION_TALKING_KEY,
    "joy",
    "irritation",
    "fear",
    "sadness",
    "surprise",
];

/// Tier 2 expression keys generated in the background while playing (lower priority).
pub const TIER_2_KEYS: [&str; 8] = [
    "trust",
    "pride",
    "amusement",
    "attraction",
    "disgust",
    "embarrassment",
    "affection",
    "jealousy",
];

/// Returns 3 distinct, vivid, full-body expression and posture cues for each of the 14 closed
/// schedule keys (safe, original fantasy staging with zero third-party Product Identity).
#[must_use]
pub fn variation_cues_for(key: &str) -> [&'static str; STRIP_VARIATIONS] {
    match key.trim().to_ascii_lowercase().as_str() {
        "talking" => [
            concat!(
                "calm open-mouth mid-sentence speaking pose, relaxed upright stance, ",
                "one hand raised slightly at waist height in an inviting conversational gesture"
            ),
            concat!(
                "emphatic speaking pose with lifted eyebrows and animated expression, ",
                "leaning slightly forward, open-palm hand gesture emphasizing a point"
            ),
            concat!(
                "intense accented speaking beat with focused gaze and determined mouth shape, ",
                "weight shifted onto front foot, decisive pointing or clenched-fist gesture"
            ),
        ],
        "joy" => [
            concat!(
                "warm bright smile with crinkling eyes, open relaxed shoulders, ",
                "hands resting lightly at sides in cheerful ease"
            ),
            concat!(
                "beaming celebratory grin with raised chin, ",
                "one hand lifted in an enthusiastic wave or triumphant gesture, buoyant stance"
            ),
            concat!(
                "radiant full-hearted laugh with head tilted slightly back, ",
                "open arms and lively forward step full of energy"
            ),
        ],
        "irritation" => [
            concat!(
                "tight-lipped frown with furrowed brow, arms crossed firmly over the chest, ",
                "weight shifted onto one hip in impatient annoyance"
            ),
            concat!(
                "sharp scowl with narrowed eyes, ",
                "one hand raised to rub the bridge of the nose or temple, tense squared shoulders"
            ),
            concat!(
                "exasperated glare with clenched jaw, hands planted firmly on hips, ",
                "rigid forward-leaning posture"
            ),
        ],
        "fear" => [
            concat!(
                "wide uneasy eyes and parted lips, shoulders drawn inward, ",
                "hands raised defensively near the torso, weight shifted back"
            ),
            concat!(
                "startled tense recoil with raised brows, leaning away on the back foot, ",
                "arms guarded across the chest in high alert"
            ),
            concat!(
                "anxious huddled stance with darting glance to the side, ",
                "knees slightly bent ready to bolt, clenched fingers held close"
            ),
        ],
        "sadness" => [
            concat!(
                "downcast misty eyes and gentle sighing mouth, slightly slumped shoulders, ",
                "hands clasped low in front"
            ),
            concat!(
                "melancholic distant gaze with tilted head, ",
                "one hand resting thoughtfully over the heart or opposite arm, quiet heavy posture"
            ),
            concat!(
                "deep sorrowful expression with lowered brow, arms hanging loosely at sides, ",
                "subdued inward-turned stance"
            ),
        ],
        "surprise" => [
            concat!(
                "wide-eyed look of sudden realization with raised eyebrows and parted mouth, ",
                "slight backward step, hands lifted halfway"
            ),
            concat!(
                "astonished gasp with open palms raised near shoulder height, ",
                "upright alert torso, heels braced"
            ),
            concat!(
                "startled double-take with head turned slightly and brows arched high, ",
                "one hand pressed lightly to the chest"
            ),
        ],
        "trust" => [
            concat!(
                "steady warm eye contact and reassuring soft smile, ",
                "open unguarded posture with palms visible at sides"
            ),
            concat!(
                "calm dependable nod with relaxed brow, ",
                "one hand resting sincerely over the chest, grounded balanced stance"
            ),
            concat!(
                "welcoming open-armed gesture with gentle confident expression, ",
                "leaning slightly forward in attentive solidarity"
            ),
        ],
        "pride" => [
            concat!(
                "composed triumphant smirk with chin lifted high, chest out, ",
                "hands resting confidently on hips"
            ),
            concat!(
                "regal self-assured gaze with raised brow, ",
                "arms folded with effortless authority, tall grounded stance"
            ),
            concat!(
                "boastful victorious grin, one thumb hooked into the belt or hand gesturing ",
                "proudly toward self, broad heroic posture"
            ),
        ],
        "amusement" => [
            concat!(
                "playful lopsided smirk with sparkling eyes, head tilted slightly, ",
                "one hand resting casually at the waist"
            ),
            concat!(
                "suppressed chuckle with hand half-raised near the mouth, ",
                "relaxed leaning stance, shoulders lifted in mirth"
            ),
            concat!(
                "delighted carefree grin with eyebrows playfully arched, ",
                "open gesturing hands enjoying a good joke"
            ),
        ],
        "attraction" => [
            concat!(
                "soft charmed smile with warm attentive gaze, head inclined gently to one side, ",
                "relaxed graceful posture"
            ),
            concat!(
                "flirtatious coy glance with subtle blush and slight smirk, ",
                "one hand touching collar or hair lightly, poised stance"
            ),
            concat!(
                "captivated admiring expression with bright eyes, ",
                "leaning slightly forward with open inviting body language"
            ),
        ],
        "disgust" => [
            concat!(
                "wrinkled nose and curled upper lip, head pulled back slightly, ",
                "one hand raised palm-out in distaste"
            ),
            concat!(
                "skeptical grimace with squinted eyes, torso angled away, ",
                "arms folded tightly to keep distance"
            ),
            concat!(
                "visceral recoil with grimacing mouth and furrowed brow, ",
                "stepping half a pace back with both hands held clear"
            ),
        ],
        "embarrassment" => [
            concat!(
                "flustered sheepish smile with averted eyes, ",
                "one hand rubbing the back of the neck awkwardly, hunched shoulders"
            ),
            concat!(
                "blushing chagrined expression with tight lips, ",
                "arms hugged close and feet turned slightly inward"
            ),
            concat!(
                "awkward flustered grimace with wide uneasy eyes, ",
                "both hands raised defensively in a hurried apologetic gesture"
            ),
        ],
        "affection" => [
            concat!(
                "tender gentle smile with soft fond eyes, head tilted warmly, ",
                "hands clasped comfortably near the heart"
            ),
            concat!(
                "caring reassuring expression with relaxed brows, ",
                "one hand extended softly in a comforting gesture, warm leaning stance"
            ),
            concat!(
                "deeply devoted glowing smile, open welcoming shoulders, ",
                "relaxed affectionate posture full of warmth"
            ),
        ],
        "jealousy" => [
            concat!(
                "guarded side-long glare with narrowed eyes and tight mouth, ",
                "arms crossed defensively, stiff angled posture"
            ),
            concat!(
                "envious brooding scowl with furrowed brow, chin tucked slightly, ",
                "one hand clenched at the side"
            ),
            concat!(
                "begrudging tense expression with watchful sidelong stare, ",
                "weight shifted back on one heel, rigid shoulders"
            ),
        ],
        "damage_light" => [
            concat!(
                "visibly bruised cheek and split lip, scuffed ruffled clothing, ",
                "nursing jaw with one hand in a wary wincing stance, ",
                "keeping the exact same locked face and outfit from the reference sheet"
            ),
            concat!(
                "fresh facial bruise and disheveled collar, scuffed dusty sleeves, ",
                "one hand clutching sore ribs while leaning slightly back in guarded discomfort, ",
                "keeping the exact same locked face and outfit from the reference sheet"
            ),
            concat!(
                "wincing grimace with bruised cheekbone and grazed brow, rumpled scuffed attire, ",
                "braced wary posture with shoulders hunched defensively, ",
                "keeping the exact same locked face and outfit from the reference sheet"
            ),
        ],
        "damage_heavy" => [
            concat!(
                "heavily battered with bruised swollen face, torn and blood-smudged clothing, ",
                "staggering off-balance stance clutching a painful side wound with one arm, ",
                "keeping the exact same locked face and outfit from the reference sheet"
            ),
            concat!(
                "severely roughed-up with darkened eye, split lip, ripped scuffed garments, ",
                "hunched defensive stance shielding battered ribs with one hand raised weakly, ",
                "keeping the exact same locked face and outfit from the reference sheet"
            ),
            concat!(
                "exhausted badly bruised expression with disheveled hair and torn blood-smudged attire, ",
                "knees bent in a staggering wounded crouch bracing against pain, ",
                "keeping the exact same locked face and outfit from the reference sheet"
            ),
        ],
        _ => [
            "calm neutral standing pose with relaxed expression and balanced posture",
            "attentive upright standing pose with subtle brow lift and open hands",
            "engaged poised standing pose with focused gaze and ready stance",
        ],
    }
}

/// Deterministic Tier-2 -> Tier-1 mood fallback used while Tier 2 strips are still generating
/// (or when an unrecognized mood key is requested).
#[must_use]
pub fn fallback_mood_key(emotion: &str) -> &'static str {
    match emotion.trim().to_ascii_lowercase().as_str() {
        "amusement" | "affection" | "trust" | "pride" | "attraction" => "joy",
        "disgust" | "jealousy" => "irritation",
        "embarrassment" => "fear",
        _ => "joy",
    }
}

pub(in crate::creation::expressions) fn canonical_mood_key(raw: &str) -> &'static str {
    let lower = raw.trim().to_ascii_lowercase();
    for key in TIER_1_KEYS.iter().chain(TIER_2_KEYS.iter()) {
        if *key == lower {
            return key;
        }
    }
    match lower.as_str() {
        "curious" | "alert" | "startled" => "surprise",
        "pensive" | "solemn" | "worried" => "sadness",
        "angry" | "annoyed" | "hostile" => "irritation",
        "nervous" | "afraid" | "wary" => "fear",
        _ => "trust",
    }
}

pub(in crate::creation::expressions) fn resolve_variation_cues(
    app: &AppState,
    mood_key: &str,
) -> [String; STRIP_VARIATIONS] {
    let normalized = mood_key.trim().to_ascii_lowercase();
    if let Some(plan) = app.narrative().lua_runtime().plan_expressions(Some(app))
        && let Some(slot) = plan
            .slots
            .into_iter()
            .find(|slot| slot.key.trim().eq_ignore_ascii_case(&normalized))
        && slot.cues.iter().all(|cue| !cue.trim().is_empty())
    {
        return slot.cues;
    }
    variation_cues_for(mood_key).map(str::to_owned)
}
