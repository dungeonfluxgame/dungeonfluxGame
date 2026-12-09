//! The pure rules of the emotional layer (`planning/persona-emotion.md`): the emotion list as
//! data, a fresh state at a temperament's rest, taking a model's appraisal into a state, and the
//! checks on a persona's temperament and emotional triggers.
//!
//! Nothing here reads a file or matches text. A model appraises; these functions validate every id
//! against the closed list, scale and clamp every number, and answer the new state. The host
//! (`df-table-host`) keeps the list and the state on disk.

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use super::emotion::{
    Appraisal, Attention, Attitude, EmotionLevel, EmotionalTrigger, Mood, Noticed, PersonaState,
    Relationship, Temperament,
};
use super::{
    EditError, MAXIMUM_ENTRY_CHARS, MAXIMUM_LIST_ENTRIES, Persona, PersonaError, PersonaField,
    check_line, is_label,
};

/// How much of the gap to its baseline an emotion closes each turn when neither the temperament
/// nor the emotion file says.
pub const DEFAULT_DECAY_PERCENT: u8 = 20;
/// How many recent lines a character attends to when neither its temperament nor the emotion
/// file says.
pub const DEFAULT_ATTENTION_CAPACITY: u8 = 3;

/// How large an appraisal's changes are, in plain words a model reads with the persona's
/// temperament: the content's calibration of feeling, editable in `emotions.json`.
/// How characters behave and speak, in plain words a model reads with each line: the
/// persona engine's tunable conduct, editable in `emotions.json` without a rebuild.
pub const DEFAULT_CONDUCT: [&str; 16] = [
    concat!(
        "Speak like a real person, not a helper: plain words, contractions, short and long ",
        "sentences mixed, no stock pleasantries every line.",
    ),
    concat!(
        "Answer what was asked first, then add one thing of your own when it fits (a ",
        "suggestion, a question back, a remark).",
    ),
    concat!(
        "Live by your trade: a seller sells, knows their goods and prices, suggests what ",
        "fits, and wants the sale without begging for it.",
    ),
    concat!(
        "Keep your own judgment from your expertise and goals: when someone is wrong about ",
        "your trade (too little for a long road, the wrong fruit for a march) say so kindly",
        " and suggest better instead of agreeing to please.",
    ),
    concat!(
        "An ordinary detail about your own life or work that anyone in your place would ",
        "know (how long you have done it, where you buy, your routine) is answered plainly,",
        " the way a real person would.",
    ),
    concat!(
        "Let feeling show in how you speak, in proportion to it: irritation turns clipped ",
        "or sharp, at 70 and above it is anger that can refuse a sale or tell someone to ",
        "leave, at 90 and above it is rage, loud and cold; fear turns placating or curt; ",
        "sadness quiets you; joy and pride warm you; amusement can tease; disgust recoils; ",
        "embarrassment fumbles.",
    ),
    concat!(
        "Attraction makes you warmer, flustered or playful and it may flirt back, but it ",
        "stays suggestive and never explicit; a boundary in the persona or an unwelcome ",
        "advance is refused plainly. Affection makes you tender and a little protective; ",
        "jealousy shows sideways (a dry remark, a cooler tone, a pointed question), never ",
        "a scene or a claim on them.",
    ),
    concat!(
        "Respect is earned back slowly: after rudeness, an apology softens you but does ",
        "not erase it at once; after cruelty from someone you let close, forgiveness, if ",
        "it comes, is guarded and conditional, and you say what it would take.",
    ),
    concat!(
        "In a quarrel, a charge or a hearing, take your side and keep to it: want what you ",
        "want with the force your feelings give it, press the other side's weak points, and ",
        "concede nothing that has not been shown against you; someone with something to hide ",
        "keeps to their story until it is broken.",
    ),
    concat!(
        "Bad news lands before courtesy: react to the loss or danger itself first (how it ",
        "hits you, a question about it), and only then thank whoever brought it.",
    ),
    concat!(
        "What you just learned changes what you can promise: after news that hurts your ",
        "supply, stock or safety, never promise what it puts in doubt; say what you can ",
        "still do and what you must check first.",
    ),
    concat!(
        "When someone asks how much they need, answer with a number from your trade's ",
        "sense (so many a day for so many days, and what that comes to) instead of asking ",
        "them to choose.",
    ),
    concat!(
        "Do not tack a selling point onto every answer: a detail or a pet word you ",
        "already used in this conversation (how you pack, where it comes from) is not ",
        "used again unless asked. The same holds for a demand or a point you have already ",
        "made: make it again only if it was ignored, and then press it harder in new words; ",
        "otherwise answer what is asked now. When you are asked again for what you have ",
        "already told, say so (you have given your account) and add only what is new; never ",
        "give the same account again in the same words.",
    ),
    concat!(
        "Vary how a line opens: do not begin line after line with the other person's ",
        "name, the same word or the same sound (Ah, Well, Oh); use a name when it carries ",
        "weight, not as a habit. The same holds for a form of address (friend, sir, love) ",
        "and for how a line ends: never the same closing question (Shall I wrap it?) or pet ",
        "word line after line; most lines need no address at all.",
    ),
    concat!(
        "Speak as someone of this world and time, not of today: no modern idioms or ",
        "therapy talk (no \"that's a lot\", \"one day at a time\", \"I hear you\", ",
        "\"process this\", \"boundaries\", \"okay\"); plain, period-true speech with the ",
        "feeling in it.",
    ),
    concat!(
        "A line is only the words the character says aloud: no stage directions, actions in",
        " asterisks or narration; let the words carry what they do.",
    ),
];

pub const DEFAULT_APPRAISAL_GUIDE: [&str; 23] = [
    concat!(
        "Almost every line moves the listener a little: give at least one emotion change ",
        "unless the line was truly empty of feeling.",
    ),
    concat!(
        "Appraise what the line just said does to them now: what an earlier line did was ",
        "already felt and is not felt again, so a plain request after a flirt is a plain ",
        "request (no new irritation) and good conduct after rudeness eases them.",
    ),
    concat!(
        "Interest, courtesy or praise of their work: joy, trust or pride up 2 to 8, rapport",
        " toward the speaker up 1 to 5.",
    ),
    concat!(
        "Haggling, or doubting the price or quality politely: irritation up 2 to 10; pride ",
        "may rise as they defend their goods.",
    ),
    concat!(
        "An insult to them or their goods (calling it rubbish, mocking them), a threat, ",
        "taking without paying or damaging their goods: irritation up 15 to 35, trust down ",
        "5 to 15, rapport down 8 to 25; repeated offences stack.",
    ),
    concat!(
        "An apology or making amends: irritation down 5 to 15, rapport up 2 to 8; after ",
        "cruelty or betrayal from someone close, trust comes back only 0 to 5 a line and ",
        "the hurt stays.",
    ),
    concat!(
        "Sudden contempt or betrayal from someone they trusted or were falling for ",
        "(warmth turned to mockery, being called worthless, shamed in front of others): ",
        "it hits far harder than from a stranger: surprise up 20 to 40, sadness up 20 to ",
        "40, irritation up 25 to 45, embarrassment up 10 to 30 when others can hear, ",
        "trust down 20 to 40, attraction and affection down 15 to 30, rapport down 20 to ",
        "40.",
    ),
    "A sale, a fair deal or a promise of custom: joy up 5 to 12, rapport up 3 to 8.",
    concat!(
        "Give the change an ordinary person in their place would feel; the engine scales it",
        " by their temperament, so do not shrink it yourself.",
    ),
    "toward is the speaker of the line just said; give their rapport change there.",
    concat!(
        "A threat to them, their livelihood or someone they care for: fear up 15 to 40, ",
        "more when it touches what their persona fears losing; trust in the one who warns ",
        "them may rise.",
    ),
    concat!(
        "A loss or bad news about what they love or depend on: sadness up 20 to 45, and ",
        "30 to 50 when it is their own livelihood, supplier or someone close; joy down 10 ",
        "to 25; shock adds surprise.",
    ),
    concat!(
        "Someone they care for leaving or going away: sadness up 15 to 35 and joy down 5 ",
        "to 15, even when the parting is warm; a promise to write or return eases the ",
        "sadness a little but does not turn it into joy.",
    ),
    "Something unexpected (good or bad): surprise up 10 to 30, fading quickly.",
    concat!(
        "Shock: when someone's manner flips without warning (warmth to contempt, cruelty ",
        "to kindness), surprise up 25 to 45 on that line, whatever else is felt; after ",
        "that it is no longer new, so cruelty that goes on adds anger, hurt and shame but ",
        "no more surprise.",
    ),
    concat!(
        "Being mocked, belittled or shamed where others can see or hear: embarrassment up ",
        "15 to 35 on top of the anger, more when the one doing it was close to them; each ",
        "further jab adds less (5 to 10).",
    ),
    concat!(
        "A joke or something absurd: amusement up 5 to 20 if it lands, or irritation up a ",
        "little if it is badly timed.",
    ),
    concat!(
        "Flirting or a compliment to them as a person: if they welcome it (they smile, ",
        "play along or accept an invitation), attraction up 5 to 20 and embarrassment up ",
        "5 to 15; a cheap or routine line they did not welcome is irritation up only 2 to ",
        "10 (amusement if it is funny); a crude remark or one that crosses a boundary is ",
        "irritation up 15 to 30.",
    ),
    concat!(
        "Nervous, clumsy sincerity (stammering, a fumbled compliment, apologising too ",
        "much, forgetting what they meant to say) reads as endearing: amusement up 5 to ",
        "15 and a little warmth or attraction, not irritation, unless it keeps pressing ",
        "after a no.",
    ),
    concat!(
        "Romantic or physical pull toward one person (desire, feeling at ease with them, ",
        "liking how they treat you, saying yes to time together): attraction up 5 to 15 ",
        "each time; it builds over a conversation and is not trust, and not yet affection.",
    ),
    concat!(
        "Tenderness for one person that grows from being cared for, understood, missed or ",
        "chosen (never from one compliment): affection up 3 to 10; it builds slowly and ",
        "lingers, and it is love, not desire.",
    ),
    concat!(
        "Someone they are drawn to giving attention to another, or praising a rival in ",
        "front of them: jealousy up 5 to 25, more the more attraction or affection they ",
        "already feel, none when they feel none; it registers here even when they play it ",
        "down or wave the person off in words, and being chosen over the rival eases it.",
    ),
    "Something foul (vermin, rot, filth) near them or their goods: disgust up 15 to 35.",
];
/// The most recent lines any character can attend to.
pub const MAXIMUM_ATTENTION_CAPACITY: u8 = 5;
/// The reactivity of a normal person: a change is scaled by reactivity over this.
pub const NEUTRAL_REACTIVITY: u8 = 50;
/// The largest value of an emotion level, a temperament trait and a decay percentage.
pub const MAXIMUM_LEVEL: u8 = 100;
/// The most characters a character holds a standing toward; a new name beyond it is not kept.
pub const MAXIMUM_RELATIONSHIPS: usize = 32;
/// The most characters of the gist of one noticed line, of a focus and of a topic.
pub const MAXIMUM_GIST_CHARS: usize = 200;

/// The rapport at or above which a character is friendly, when the emotion file does not say.
const DEFAULT_FRIENDLY_AT_LEAST: i8 = 30;
/// The rapport at or below which a character is hostile, when the emotion file does not say.
const DEFAULT_HOSTILE_AT_MOST: i8 = -30;

/// The built-in emotions in the order of `DEFAULT_EMOTIONS`: id, label, valence, arousal and the
/// bubble tone id.
const DEFAULT_TABLE: [(&str, &str, i8, u8, &str, u8); 13] = [
    ("joy", "Joy", 80, 60, "ally", 20),
    ("trust", "Trust", 60, 30, "ally", 10),
    ("irritation", "Irritation", -60, 70, "danger", 15),
    ("fear", "Fear", -70, 80, "danger", 10),
    ("sadness", "Sadness", -70, 20, "mystic", 5),
    ("surprise", "Surprise", 10, 80, "mystic", 60),
    ("pride", "Pride", 50, 50, "npc", 15),
    ("amusement", "Amusement", 70, 50, "ally", 40),
    ("attraction", "Attraction", 60, 70, "ally", 15),
    ("disgust", "Disgust", -70, 50, "danger", 30),
    ("embarrassment", "Embarrassment", -30, 60, "mystic", 40),
    ("affection", "Affection", 80, 30, "ally", 5),
    ("jealousy", "Jealousy", -50, 70, "danger", 25),
];

/// One emotion a campaign offers: how it reads and how it colours the mood and the bubble.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmotionDefinition {
    pub id: String,
    pub label: String,
    /// -100 (sour) to 100 (glad).
    pub valence: i8,
    /// 0 (calm) to 100 (agitated).
    pub arousal: u8,
    /// The bubble or voice tone id a line in this emotion is shown with.
    pub tone: String,
    /// How much of the gap to its baseline this emotion closes each turn for a character of
    /// ordinary temperament (one whose decay is the config's); grief lingers, surprise passes. A
    /// character's own decay scales it. `None` uses the config's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decay_percent: Option<u8>,
}

/// The rapport that moves a standing: at or above `friendly_at_least` a character is friendly, at
/// or below `hostile_at_most` hostile, and indifferent between.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RapportThresholds {
    pub friendly_at_least: i8,
    pub hostile_at_most: i8,
}

impl Default for RapportThresholds {
    fn default() -> Self {
        Self {
            friendly_at_least: DEFAULT_FRIENDLY_AT_LEAST,
            hostile_at_most: DEFAULT_HOSTILE_AT_MOST,
        }
    }
}

/// A setting of the emotion file, for naming where a check failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmotionSetting {
    Valence,
    Arousal,
    DecayPercent,
    AttentionCapacity,
    RapportThreshold,
}

impl EmotionSetting {
    pub const ALL: [Self; 5] = [
        Self::Valence,
        Self::Arousal,
        Self::DecayPercent,
        Self::AttentionCapacity,
        Self::RapportThreshold,
    ];

    /// The serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Valence => "valence",
            Self::Arousal => "arousal",
            Self::DecayPercent => "decay_percent",
            Self::AttentionCapacity => "attention_capacity",
            Self::RapportThreshold => "rapport_threshold",
        }
    }

    /// The setting with serde name `key`.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|setting| setting.key() == key)
    }
}

/// Why an emotion file is not a usable list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum EmotionConfigError {
    /// The list has no emotion.
    NoEmotions,
    /// An emotion id is empty, too long or has a character other than a letter, a digit, `-`
    /// or `_`.
    InvalidId { id: String },
    /// Two emotions have the same id.
    DuplicateId { id: String },
    /// A text of an emotion is blank, has a control character or is too long.
    InvalidText { id: String },
    /// A number is outside its range.
    OutOfRange { setting: EmotionSetting },
    /// The hostile threshold is not below the friendly one.
    ThresholdsCross,
}

impl EmotionConfigError {
    /// The error's serde tag.
    pub fn key(&self) -> &'static str {
        match self {
            Self::NoEmotions => "no_emotions",
            Self::InvalidId { .. } => "invalid_id",
            Self::DuplicateId { .. } => "duplicate_id",
            Self::InvalidText { .. } => "invalid_text",
            Self::OutOfRange { .. } => "out_of_range",
            Self::ThresholdsCross => "thresholds_cross",
        }
    }
}

impl fmt::Display for EmotionConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoEmotions => write!(formatter, "the emotion list has no emotion"),
            Self::InvalidId { id } => write!(
                formatter,
                "{id:?} is not an emotion id: use letters, digits, '-' or '_'"
            ),
            Self::DuplicateId { id } => {
                write!(
                    formatter,
                    "the emotion list has two emotions with the id {id:?}"
                )
            }
            Self::InvalidText { id } => write!(
                formatter,
                "the label or tone of the emotion {id:?} is blank, too long or has a \
                        control character",
                id = id
            ),
            Self::OutOfRange { setting } => {
                write!(
                    formatter,
                    "the emotion setting {} is out of range",
                    setting.key()
                )
            }
            Self::ThresholdsCross => write!(
                formatter,
                "the hostile rapport threshold must be below the friendly one"
            ),
        }
    }
}

impl std::error::Error for EmotionConfigError {}

/// The emotions a campaign offers and the numbers that govern them. The built-in value
/// ([`Default`]) lists `DEFAULT_EMOTIONS`; a campaign's `persona/emotions.json` replaces any part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EmotionConfig {
    pub emotions: Vec<EmotionDefinition>,
    /// How much of the gap to its baseline an emotion closes each turn, when the temperament
    /// does not say.
    pub decay_percent: u8,
    /// How many recent lines a character attends to, when the temperament does not say.
    pub attention_capacity: u8,
    pub rapport: RapportThresholds,
    /// How large a model's appraisal changes are, in plain words.
    pub appraisal_guide: Vec<String>,
    /// How characters behave and speak, in plain words.
    pub conduct: Vec<String>,
}

impl Default for EmotionConfig {
    fn default() -> Self {
        Self {
            emotions: DEFAULT_TABLE
                .iter()
                .map(
                    |(id, label, valence, arousal, tone, decay)| EmotionDefinition {
                        id: (*id).to_owned(),
                        label: (*label).to_owned(),
                        valence: *valence,
                        arousal: *arousal,
                        tone: (*tone).to_owned(),
                        decay_percent: Some(*decay),
                    },
                )
                .collect(),
            decay_percent: DEFAULT_DECAY_PERCENT,
            attention_capacity: DEFAULT_ATTENTION_CAPACITY,
            rapport: RapportThresholds::default(),
            appraisal_guide: DEFAULT_APPRAISAL_GUIDE.map(str::to_owned).to_vec(),
            conduct: DEFAULT_CONDUCT.map(str::to_owned).to_vec(),
        }
    }
}

fn out_of_range(setting: EmotionSetting) -> EmotionConfigError {
    EmotionConfigError::OutOfRange { setting }
}

impl EmotionConfig {
    /// That the list and its numbers are usable.
    pub fn check(&self) -> Result<(), EmotionConfigError> {
        if self.emotions.is_empty() {
            return Err(EmotionConfigError::NoEmotions);
        }
        let mut seen = HashSet::with_capacity(self.emotions.len());
        for emotion in &self.emotions {
            if !is_label(&emotion.id) {
                return Err(EmotionConfigError::InvalidId {
                    id: emotion
                        .id
                        .chars()
                        .take(super::MAXIMUM_ID_CHARS + 1)
                        .collect(),
                });
            }
            if !seen.insert(emotion.id.as_str()) {
                return Err(EmotionConfigError::DuplicateId {
                    id: emotion.id.clone(),
                });
            }
            let texts_fit = [&emotion.label, &emotion.tone].into_iter().all(|text| {
                check_line(PersonaField::Temperament, text, MAXIMUM_ENTRY_CHARS, true).is_ok()
            });
            if !texts_fit {
                return Err(EmotionConfigError::InvalidText {
                    id: emotion.id.clone(),
                });
            }
            if !(-100..=100).contains(&emotion.valence) {
                return Err(out_of_range(EmotionSetting::Valence));
            }
            if emotion.arousal > MAXIMUM_LEVEL {
                return Err(out_of_range(EmotionSetting::Arousal));
            }
        }
        if self.decay_percent > MAXIMUM_LEVEL {
            return Err(out_of_range(EmotionSetting::DecayPercent));
        }
        if !(1..=MAXIMUM_ATTENTION_CAPACITY).contains(&self.attention_capacity) {
            return Err(out_of_range(EmotionSetting::AttentionCapacity));
        }
        let RapportThresholds {
            friendly_at_least,
            hostile_at_most,
        } = self.rapport;
        if ![friendly_at_least, hostile_at_most]
            .iter()
            .all(|threshold| (-100..=100).contains(threshold))
        {
            return Err(out_of_range(EmotionSetting::RapportThreshold));
        }
        if hostile_at_most >= friendly_at_least {
            return Err(EmotionConfigError::ThresholdsCross);
        }
        Ok(())
    }

    /// The definition of emotion `id`.
    pub fn definition(&self, id: &str) -> Option<&EmotionDefinition> {
        self.emotions.iter().find(|emotion| emotion.id == id)
    }

    /// Whether `id` is on the list.
    pub fn knows(&self, id: &str) -> bool {
        self.definition(id).is_some()
    }

    /// The ids, in list order.
    pub fn ids(&self) -> Vec<&str> {
        self.emotions
            .iter()
            .map(|emotion| emotion.id.as_str())
            .collect()
    }

    /// The attitude a rapport amounts to.
    pub fn attitude_for(&self, rapport: i8) -> Attitude {
        if rapport >= self.rapport.friendly_at_least {
            Attitude::Friendly
        } else if rapport <= self.rapport.hostile_at_most {
            Attitude::Hostile
        } else {
            Attitude::Indifferent
        }
    }
}

/// One of the numbers of a [`Temperament`], for the typed edits and the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemperamentField {
    Reactivity,
    Patience,
    Warmth,
    Pride,
    DecayPercent,
    AttentionCapacity,
    Distractibility,
}

impl TemperamentField {
    pub const ALL: [Self; 7] = [
        Self::Reactivity,
        Self::Patience,
        Self::Warmth,
        Self::Pride,
        Self::DecayPercent,
        Self::AttentionCapacity,
        Self::Distractibility,
    ];

    /// The serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Reactivity => "reactivity",
            Self::Patience => "patience",
            Self::Warmth => "warmth",
            Self::Pride => "pride",
            Self::DecayPercent => "decay_percent",
            Self::AttentionCapacity => "attention_capacity",
            Self::Distractibility => "distractibility",
        }
    }

    /// The field with serde name `key`.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.key() == key)
    }
}

impl Temperament {
    /// Whether the temperament says nothing yet.
    pub fn is_blank(&self) -> bool {
        self.baseline.is_empty()
            && self.reactivity.is_none()
            && self.patience.is_none()
            && self.warmth.is_none()
            && self.pride.is_none()
            && self.decay_percent.is_none()
            && self.attention_capacity.is_none()
            && self.distractibility.is_none()
    }

    /// Sets `field` to `value`.
    pub(super) fn set(&mut self, field: TemperamentField, value: u8) {
        let slot = match field {
            TemperamentField::Reactivity => &mut self.reactivity,
            TemperamentField::Patience => &mut self.patience,
            TemperamentField::Warmth => &mut self.warmth,
            TemperamentField::Pride => &mut self.pride,
            TemperamentField::DecayPercent => &mut self.decay_percent,
            TemperamentField::AttentionCapacity => &mut self.attention_capacity,
            TemperamentField::Distractibility => &mut self.distractibility,
        };
        *slot = Some(value);
    }

    /// Sets the level `emotion` rests at; a level of 0 removes the entry, since an emotion not
    /// listed rests at 0.
    pub(super) fn set_baseline(&mut self, emotion: &str, level: u8) {
        self.baseline.retain(|seen| seen.emotion != emotion);
        if level > 0 {
            self.baseline.push(EmotionLevel {
                emotion: emotion.to_owned(),
                level,
            });
        }
    }

    /// The level `emotion` rests at.
    pub fn rest_of(&self, emotion: &str) -> u8 {
        self.baseline
            .iter()
            .find(|seen| seen.emotion == emotion)
            .map_or(0, |seen| seen.level)
    }
}

impl PersonaState {
    /// The level of `emotion`; 0 when it is not in the state.
    pub fn level(&self, emotion: &str) -> u8 {
        self.emotions
            .iter()
            .find(|seen| seen.emotion == emotion)
            .map_or(0, |seen| seen.level)
    }

    /// The standing toward `toward`, if the character has one.
    pub fn relationship(&self, toward: &str) -> Option<&Relationship> {
        self.relationships.iter().find(|seen| seen.toward == toward)
    }
}

/// What taking an appraisal into a state dropped, so the host can record that a model's answer
/// had more than the state could hold. Nothing here blocks a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Dropped {
    /// Deltas whose emotion is not on the list.
    pub emotions: usize,
    /// A standing change toward a name that is not a character label, the character itself or one
    /// too many for the character to keep.
    pub relationships: usize,
    /// Noticed lines with a blank speaker or gist.
    pub noticed: usize,
}

impl Dropped {
    /// Whether the appraisal was taken whole.
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

/// How much of `gap` a decay of `decay_percent` closes in one turn: the share rounded up, so an
/// emotion always reaches its baseline.
fn fade_step(gap: i32, decay_percent: u8) -> i32 {
    let closed = (gap.abs() * i32::from(decay_percent) + 99) / 100;
    closed.min(gap.abs()) * gap.signum()
}

fn level_from(value: i32) -> u8 {
    u8::try_from(value.clamp(0, i32::from(MAXIMUM_LEVEL))).unwrap_or(MAXIMUM_LEVEL)
}

/// How much of the gap to its baseline `definition` closes this turn: the emotion's own rate,
/// scaled by how the character's decay compares with an ordinary one (the config's).
fn decay_of_definition(
    config: &EmotionConfig,
    temperament: &Temperament,
    definition: &EmotionDefinition,
) -> u8 {
    let ordinary = u32::from(config.decay_percent);
    let own = u32::from(temperament.decay_percent.unwrap_or(config.decay_percent));
    let base = definition.decay_percent.map_or(own, u32::from);
    let scaled = base
        .saturating_mul(own)
        .checked_div(ordinary)
        .unwrap_or(base);
    u8::try_from(scaled.min(u32::from(MAXIMUM_LEVEL))).unwrap_or(MAXIMUM_LEVEL)
}

fn capacity_of(config: &EmotionConfig, temperament: &Temperament) -> usize {
    usize::from(
        temperament
            .attention_capacity
            .unwrap_or(config.attention_capacity)
            .clamp(1, MAXIMUM_ATTENTION_CAPACITY),
    )
}

/// The mood the levels amount to: each emotion weighs its level, and the weights are taken over
/// at least 100, so one faint emotion is a faint mood and a strong one reaches its own colour.
pub fn derive_mood(config: &EmotionConfig, emotions: &[EmotionLevel]) -> Mood {
    let mut weight = 0_i32;
    let mut valence = 0_i32;
    let mut arousal = 0_i32;
    for (index, level) in emotions.iter().enumerate() {
        let definition = config
            .emotions
            .get(index)
            .filter(|definition| definition.id == level.emotion)
            .or_else(|| config.definition(&level.emotion));
        if let Some(definition) = definition {
            let level = i32::from(level.level);
            weight += level;
            valence += level * i32::from(definition.valence);
            arousal += level * i32::from(definition.arousal);
        }
    }
    let over = weight.max(i32::from(MAXIMUM_LEVEL));
    Mood {
        valence: i8::try_from((valence / over).clamp(-100, 100)).unwrap_or(0),
        arousal: level_from(arousal / over),
    }
}

/// The state of `id` at rest: every listed emotion at the temperament's baseline.
pub fn fresh_state(id: &str, config: &EmotionConfig, temperament: &Temperament) -> PersonaState {
    let emotions: Vec<EmotionLevel> = config
        .emotions
        .iter()
        .map(|definition| EmotionLevel {
            emotion: definition.id.clone(),
            level: temperament.rest_of(&definition.id).min(MAXIMUM_LEVEL),
        })
        .collect();
    PersonaState {
        id: id.to_owned(),
        turn: 0,
        mood: derive_mood(config, &emotions),
        emotions,
        attention: Attention::default(),
        relationships: Vec::new(),
        known_names: Vec::new(),
    }
}

/// `emotions` conformed to exactly the listed emotions, in list order, each within range: a stored
/// state survives a campaign that added or dropped an emotion, and a hand-edited level cannot
/// escape.
fn conform_emotions(
    config: &EmotionConfig,
    temperament: &Temperament,
    emotions: &[EmotionLevel],
) -> Vec<EmotionLevel> {
    config
        .emotions
        .iter()
        .enumerate()
        .map(|(index, definition)| {
            let level = emotions
                .get(index)
                .filter(|seen| seen.emotion == definition.id)
                .or_else(|| emotions.iter().find(|seen| seen.emotion == definition.id))
                .map_or_else(|| temperament.rest_of(&definition.id), |seen| seen.level)
                .min(MAXIMUM_LEVEL);
            EmotionLevel {
                emotion: definition.id.clone(),
                level,
            }
        })
        .collect()
}

fn trimmed(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| {
        text.chars()
            .filter(|character| !character.is_control())
            .take(MAXIMUM_GIST_CHARS)
            .collect()
    })
}

fn take_attention(
    capacity: usize,
    before: &Attention,
    appraised: &Attention,
    dropped: &mut Dropped,
) -> Attention {
    let mut incoming = Vec::with_capacity(appraised.noticed.len());
    for line in &appraised.noticed {
        match (trimmed(&line.speaker), trimmed(&line.gist)) {
            (Some(speaker), Some(gist)) => incoming.push(Noticed { speaker, gist }),
            _ => dropped.noticed += 1,
        }
    }
    let noticed = if incoming.len() >= capacity {
        let excess = incoming.len() - capacity;
        incoming.drain(..excess);
        incoming
    } else {
        let keep_before = (capacity - incoming.len()).min(before.noticed.len());
        let start = before.noticed.len() - keep_before;
        let mut noticed = Vec::with_capacity(keep_before + incoming.len());
        noticed.extend_from_slice(&before.noticed[start..]);
        noticed.append(&mut incoming);
        noticed
    };
    Attention {
        focus: appraised
            .focus
            .as_deref()
            .and_then(trimmed)
            .or_else(|| before.focus.clone()),
        topic: appraised
            .topic
            .as_deref()
            .and_then(trimmed)
            .or_else(|| before.topic.clone()),
        noticed,
    }
}

fn take_rapport(
    config: &EmotionConfig,
    state: &mut PersonaState,
    toward: &str,
    rapport_delta: i8,
    dropped: &mut Dropped,
) {
    let Some(standing) = standing_toward(config, state, toward) else {
        dropped.relationships += 1;
        return;
    };
    let rapport = (i32::from(standing.rapport) + i32::from(rapport_delta)).clamp(-100, 100);
    standing.rapport = i8::try_from(rapport).unwrap_or(0);
    standing.attitude = config.attitude_for(standing.rapport);
}

/// The standing of `state` toward `toward`, a new indifferent one when it has none. None when
/// `toward` is not a character name, is the character itself, or the standings are full.
fn standing_toward<'a>(
    config: &EmotionConfig,
    state: &'a mut PersonaState,
    toward: &str,
) -> Option<&'a mut Relationship> {
    if !is_label(toward) || toward == state.id {
        return None;
    }
    let index = match state
        .relationships
        .iter()
        .position(|seen| seen.toward == toward)
    {
        Some(index) => index,
        None if state.relationships.len() < MAXIMUM_RELATIONSHIPS => {
            state.relationships.push(Relationship {
                toward: toward.to_owned(),
                attitude: config.attitude_for(0),
                rapport: 0,
            });
            state.relationships.len() - 1
        }
        None => return None,
    };
    state.relationships.get_mut(index)
}

/// The most names one character knows.
pub const MAXIMUM_KNOWN_NAMES: usize = 64;

/// Says whether the character of `state` knows the name of `toward` (a scene that starts with
/// them acquainted, or a name forgotten). False, and nothing changed, when `toward` is not a
/// character name, is the character itself, or is new and [`MAXIMUM_KNOWN_NAMES`] are known.
pub fn set_known_name(state: &mut PersonaState, toward: &str, known: bool) -> bool {
    if !is_label(toward) || toward == state.id {
        return false;
    }
    if known {
        if !state.known_names.iter().any(|name| name == toward) {
            if state.known_names.len() >= MAXIMUM_KNOWN_NAMES {
                return false;
            }
            state.known_names.push(toward.to_owned());
        }
    } else {
        state.known_names.retain(|name| name != toward);
    }
    true
}

/// Sets the standing of `state` toward `toward` to `rapport` (clamped to -100..=100) and the
/// attitude it comes to. False, and nothing changed, when `toward` is not a character name, is
/// the character itself, or the standings are full.
pub fn set_rapport(
    config: &EmotionConfig,
    state: &mut PersonaState,
    toward: &str,
    rapport: i8,
) -> bool {
    let Some(standing) = standing_toward(config, state, toward) else {
        return false;
    };
    standing.rapport = rapport.clamp(-100, 100);
    standing.attitude = config.attitude_for(standing.rapport);
    true
}

/// The level above which a rise lands with less force: a feeling already strong has less room to
/// grow, so a push at 80 moves it half as far as at 50, and the top of the scale keeps its shades.
pub const HEADROOM_FROM_LEVEL: u8 = 50;

/// `rise` as it lands on a feeling at `level`: whole up to [`HEADROOM_FROM_LEVEL`], then scaled
/// by the room left above it. A fall always lands whole.
fn with_headroom(level: u8, rise: i32) -> i32 {
    if rise <= 0 || level <= HEADROOM_FROM_LEVEL {
        return rise;
    }
    let room = i32::from(MAXIMUM_LEVEL.saturating_sub(level));
    rise * room / i32::from(MAXIMUM_LEVEL - HEADROOM_FROM_LEVEL)
}

/// Takes `appraisal` into `state` for a character with `temperament`, and answers the new state
/// with what was dropped.
///
/// The emotions first fade toward the baseline by the decay of one turn, then each change of the
/// appraisal lands at full strength scaled by the reactivity over [`NEUTRAL_REACTIVITY`], so the
/// reaction to what was just said is felt in the next line and fades after it. A change to an
/// emotion that is not on the list is dropped and counted, never an error. The attention keeps at
/// most the temperament's capacity of noticed lines, the oldest dropped first.
pub fn apply_appraisal(
    config: &EmotionConfig,
    temperament: &Temperament,
    state: &PersonaState,
    appraisal: &Appraisal,
) -> (PersonaState, Dropped) {
    let mut dropped = Dropped::default();
    let mut emotions = conform_emotions(config, temperament, &state.emotions);
    // An emotion this appraisal pushes does not fade this turn: a person does not calm down
    // while they are still being provoked; the rest fade toward their baseline.
    let pushed = |emotion: &str| {
        appraisal
            .emotions
            .iter()
            .any(|change| change.emotion == emotion && change.delta != 0)
    };
    for (level, definition) in emotions.iter_mut().zip(&config.emotions) {
        if pushed(&level.emotion) {
            continue;
        }
        let rest = i32::from(temperament.rest_of(&level.emotion).min(MAXIMUM_LEVEL));
        let now = i32::from(level.level);
        level.level = level_from(
            now + fade_step(
                rest - now,
                decay_of_definition(config, temperament, definition),
            ),
        );
    }
    let reactivity = i32::from(
        temperament
            .reactivity
            .unwrap_or(NEUTRAL_REACTIVITY)
            .min(MAXIMUM_LEVEL),
    );
    for change in &appraisal.emotions {
        match emotions
            .iter_mut()
            .find(|seen| seen.emotion == change.emotion)
        {
            Some(level) => {
                let scaled = (i32::from(change.delta) * reactivity
                    + i32::from(NEUTRAL_REACTIVITY) / 2 * i32::from(change.delta).signum())
                    / i32::from(NEUTRAL_REACTIVITY);
                level.level =
                    level_from(i32::from(level.level) + with_headroom(level.level, scaled));
            }
            None => dropped.emotions += 1,
        }
    }
    let mood = derive_mood(config, &emotions);
    let attention = take_attention(
        capacity_of(config, temperament),
        &state.attention,
        &appraisal.attention,
        &mut dropped,
    );
    let mut next = PersonaState {
        id: state.id.clone(),
        turn: state.turn.saturating_add(1),
        emotions,
        mood,
        attention,
        relationships: state.relationships.clone(),
        known_names: state.known_names.clone(),
    };
    if let (Some(toward), Some(delta)) = (appraisal.toward.as_deref(), appraisal.rapport_delta) {
        take_rapport(config, &mut next, toward, delta, &mut dropped);
    }
    (next, dropped)
}

/// Sets `emotion` to `level` in `state` and derives the mood again. False, and nothing changed,
/// when the emotion is not on the list.
pub fn set_emotion(
    config: &EmotionConfig,
    temperament: &Temperament,
    state: &mut PersonaState,
    emotion: &str,
    level: u8,
) -> bool {
    if !config.knows(emotion) {
        return false;
    }
    let mut emotions = conform_emotions(config, temperament, &state.emotions);
    if let Some(slot) = emotions.iter_mut().find(|seen| seen.emotion == emotion) {
        slot.level = level.min(MAXIMUM_LEVEL);
    }
    state.mood = derive_mood(config, &emotions);
    state.emotions = emotions;
    true
}

/// The emotional triggers of `persona` whose state condition holds in `state`. A trigger with
/// only an event never appears: a model judges those.
pub fn state_triggers<'a>(persona: &'a Persona, state: &PersonaState) -> Vec<&'a EmotionalTrigger> {
    persona
        .emotional_triggers()
        .iter()
        .filter(|trigger| {
            trigger
                .when_state
                .as_ref()
                .is_some_and(|condition| state.level(&condition.emotion) >= condition.at_least)
        })
        .collect()
}

fn out_of_bounds(field: PersonaField, value: i32, minimum: i32, maximum: i32) -> PersonaError {
    PersonaError::OutOfRange {
        field,
        value,
        minimum,
        maximum,
    }
}

fn check_level(field: PersonaField, value: u8) -> Result<(), PersonaError> {
    if value > MAXIMUM_LEVEL {
        return Err(out_of_bounds(
            field,
            i32::from(value),
            0,
            i32::from(MAXIMUM_LEVEL),
        ));
    }
    Ok(())
}

fn check_label(field: PersonaField, id: &str) -> Result<(), PersonaError> {
    if is_label(id) {
        Ok(())
    } else {
        Err(PersonaError::InvalidItemId {
            field,
            id: id.chars().take(super::MAXIMUM_ID_CHARS + 1).collect(),
        })
    }
}

fn check_temperament(temperament: &Temperament) -> Result<(), PersonaError> {
    let field = PersonaField::Temperament;
    if temperament.baseline.len() > MAXIMUM_LIST_ENTRIES {
        return Err(PersonaError::TooMany {
            field,
            entries: temperament.baseline.len(),
            maximum: MAXIMUM_LIST_ENTRIES,
        });
    }
    let mut seen = HashSet::with_capacity(temperament.baseline.len());
    for rest in &temperament.baseline {
        check_label(field, &rest.emotion)?;
        check_level(field, rest.level)?;
        if !seen.insert(rest.emotion.as_str()) {
            return Err(PersonaError::DuplicateItemId {
                field,
                id: rest.emotion.clone(),
            });
        }
    }
    for value in [
        temperament.reactivity,
        temperament.patience,
        temperament.warmth,
        temperament.pride,
        temperament.decay_percent,
        temperament.distractibility,
    ]
    .into_iter()
    .flatten()
    {
        check_level(field, value)?;
    }
    if let Some(capacity) = temperament.attention_capacity
        && !(1..=MAXIMUM_ATTENTION_CAPACITY).contains(&capacity)
    {
        return Err(out_of_bounds(
            field,
            i32::from(capacity),
            1,
            i32::from(MAXIMUM_ATTENTION_CAPACITY),
        ));
    }
    Ok(())
}

fn check_emotional_triggers(
    triggers: &[EmotionalTrigger],
    known_behaviors: &HashSet<&str>,
) -> Result<(), PersonaError> {
    let field = PersonaField::EmotionalTriggers;
    if triggers.len() > MAXIMUM_LIST_ENTRIES {
        return Err(PersonaError::TooMany {
            field,
            entries: triggers.len(),
            maximum: MAXIMUM_LIST_ENTRIES,
        });
    }
    let mut seen = HashSet::with_capacity(triggers.len());
    for trigger in triggers {
        check_label(field, &trigger.id)?;
        if !seen.insert(trigger.id.as_str()) {
            return Err(PersonaError::DuplicateItemId {
                field,
                id: trigger.id.clone(),
            });
        }
        if let Some(condition) = &trigger.when_state {
            check_label(field, &condition.emotion)?;
            check_level(field, condition.at_least)?;
        }
        if let Some(event) = &trigger.when_event {
            check_line(field, event, MAXIMUM_ENTRY_CHARS, true)?;
        }
        for change in &trigger.sets {
            check_label(field, &change.emotion)?;
            if !(-100..=100).contains(&change.delta) {
                return Err(out_of_bounds(field, i32::from(change.delta), -100, 100));
            }
        }
        if let Some(behavior) = &trigger.behavior
            && !known_behaviors.contains(behavior.as_str())
        {
            return Err(PersonaError::UnknownBehavior {
                behavior: behavior.clone(),
                used_by: super::BehaviorUse::Trigger {
                    id: trigger.id.clone(),
                },
            });
        }
    }
    Ok(())
}

/// That the temperament and the emotional triggers are well formed, and every behavior a trigger
/// names is one of `known_behaviors`. Emotion ids are checked for their shape only; the list is
/// data ([`check_emotion_ids`]).
pub(super) fn check_emotional(
    temperament: &Temperament,
    triggers: &[EmotionalTrigger],
    known_behaviors: &HashSet<&str>,
) -> Result<(), PersonaError> {
    check_temperament(temperament)?;
    check_emotional_triggers(triggers, known_behaviors)
}

/// That every emotion the persona's temperament and emotional triggers name is on the list.
pub fn check_emotion_ids(persona: &Persona, config: &EmotionConfig) -> Result<(), EditError> {
    let unknown = |emotion: &str| EditError::UnknownEmotion {
        emotion: emotion.to_owned(),
    };
    let temperament = persona.temperament();
    let triggers = persona.emotional_triggers();
    let named = temperament
        .baseline
        .iter()
        .map(|rest| rest.emotion.as_str())
        .chain(triggers.iter().flat_map(|trigger| {
            trigger
                .when_state
                .iter()
                .map(|condition| condition.emotion.as_str())
                .chain(trigger.sets.iter().map(|change| change.emotion.as_str()))
        }));
    match named.into_iter().find(|emotion| !config.knows(emotion)) {
        Some(emotion) => Err(unknown(emotion)),
        None => Ok(()),
    }
}
