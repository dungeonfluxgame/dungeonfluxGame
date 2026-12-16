//! Narration request/reply types, moments, and answer parsers.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::prompts::ALWAYS_NARRATED;
use crate::dev_http::DevReply;
use crate::persona::story::{StoryError, StoryRouteError, flag_of, malformed};

/// Why the narrator may speak now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Moment {
    /// The party has just come to the place.
    Arrival,
    /// A thing was just looked at closely.
    Found,
    /// What a thing means was just worked out.
    WorkedOut,
    /// The party is stuck: the talk has gone round with nothing new found (the clue route's
    /// `stalled`), so the narrator gives a hint.
    Stalled,
    /// The party is on the way from the place to the next, at one stage of it (`story_way`).
    Approach,
    /// The hero looked without a close-up to cut to: the view, a way, a person or a thing.
    Look,
    /// The hero did something in place: its outcome.
    Act,
    /// The player asked the game master a question: its answer, from the world as it stands.
    Answer,
    /// The danger of the place comes upon the party while they are there (a seated table's
    /// middle place, `NextMove::danger`): what everyone there sees and hears as it begins.
    /// Always spoken; a player is then asked what they do about it.
    Danger,
    /// A structured encounter begins at a place or on a travel stage. Always spoken.
    Encounter,
    /// A foreshadowed surprise springs in play, shifting what is known. Always spoken.
    Surprise,
    /// A hero did something about the danger that has struck where play is (`told.deed`, and how
    /// a roll on it came out): what it does to the danger. Always spoken.
    Stand,
    /// The story has ended: its closing, from what happened in play and what was found. Always
    /// spoken; the story's mark, the clue board and the turn cue come down with it.
    Epilogue,
}

impl Moment {
    pub const ALL: [Self; 13] = [
        Self::Arrival,
        Self::Found,
        Self::WorkedOut,
        Self::Stalled,
        Self::Approach,
        Self::Look,
        Self::Act,
        Self::Answer,
        Self::Danger,
        Self::Encounter,
        Self::Surprise,
        Self::Stand,
        Self::Epilogue,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Arrival => "arrival",
            Self::Found => "found",
            Self::WorkedOut => "worked_out",
            Self::Stalled => "stalled",
            Self::Approach => "approach",
            Self::Look => "look",
            Self::Act => "act",
            Self::Answer => "answer",
            Self::Danger => "danger",
            Self::Encounter => "encounter",
            Self::Surprise => "surprise",
            Self::Stand => "stand",
            Self::Epilogue => "epilogue",
        }
    }

    /// Whether the moment is of the world as it stands (a look, an act), told from the active
    /// place and the hero's deed, with or without a story; the narrator always speaks at one.
    pub fn of_the_world(self) -> bool {
        matches!(self, Self::Look | Self::Act | Self::Answer)
    }

    /// Whether the moment closes a story (a stand against its danger, its epilogue): told from
    /// the story with its truth in the narrator's own view, and always spoken.
    pub fn closes(self) -> bool {
        matches!(self, Self::Stand | Self::Epilogue)
    }

    /// Whether the moment is told from the story's own side of the place and always spoken: its
    /// danger, an active encounter, a springing surprise, or a moment that closes the story.
    pub fn always_told(self) -> bool {
        matches!(self, Self::Danger | Self::Encounter | Self::Surprise) || self.closes()
    }

    /// The moment its key names.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|moment| moment.key() == key)
    }
}

/// The body of `POST /dev/persona/story/narrate`.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NarrateRequest {
    /// The story's place play is at (one of its scenes).
    pub place: String,
    pub moment: Moment,
    /// The lines said at the place so far, oldest first, each `<id>: <line>`.
    #[serde(default)]
    pub recent: Vec<String>,
    /// At a finding or a thing worked out: the pieces of evidence (ids) the move just seen or
    /// worked out, which the narrator's line is about (`known.just_now`).
    #[serde(default)]
    pub clues: Vec<String>,
    /// At a look or an act: whose deed it is and what it was.
    #[serde(default)]
    pub told: Told,
    #[serde(default)]
    pub model: Option<String>,
}

/// What the narrator is told of a look or an act: the hero (a persona id), the deed in their own
/// words, how a roll on it came out when one was made, and what the plate on screen shows.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Told {
    #[serde(default)]
    pub hero: Option<String>,
    #[serde(default)]
    pub deed: Option<String>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub scene: Option<String>,
    /// What the hero's own eyes find on the plate now (a perception of the picture itself).
    #[serde(default)]
    pub seen: Vec<String>,
    /// The ways on from here, as the player is offered them, for an answer of what they can do.
    #[serde(default)]
    pub ways: Vec<String>,
    /// The look reads writing on what it looks at (a sign, a milestone, a notice).
    #[serde(default)]
    pub reads: bool,
    /// How the hero looks, so a figure on the plate who looks so is told as "you".
    #[serde(default)]
    pub hero_look: Option<String>,
    /// At a look into something (through its window or door): what is looked into, its name and
    /// look; what is inside is told, never the outside.
    #[serde(default)]
    pub looks_into: Option<String>,
    /// At an act: the rules say the hero cannot do it (yet), so nothing of it happens.
    #[serde(default)]
    pub impossible: bool,
    /// At an act: the hero goes into no place and nowhere else in it.
    #[serde(default)]
    pub stays: bool,
    /// At an act: the stance the hero holds after it.
    #[serde(default)]
    pub stance: Option<String>,
    /// At an act of speech: the hero's words got no answer from anyone there.
    #[serde(default)]
    pub unanswered: bool,
    /// The hero has just moved to a new location; the DM describes the arrival and may attach a
    /// subtle narrative hint from the active story to steer play.
    #[serde(default)]
    pub arrival: bool,
}

/// The narrator's word, or none when silence serves better.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Narration {
    pub line: Option<String>,
}

/// The answer of the route.
pub type NarrateReply = DevReply<Narration, StoryRouteError>;

/// The narrator's answer: the line when it speaks, none when it keeps silent.
pub(in crate::persona) fn read_narration(answer: &Value) -> Result<Option<String>, StoryError> {
    if !flag_of(answer, "speak")? {
        return Ok(None);
    }
    match answer.get("line").and_then(Value::as_str).map(str::trim) {
        Some(line) if !line.is_empty() => Ok(Some(line.to_owned())),
        _ => Err(malformed("the narrator speaks with no line")),
    }
}

/// The narrator's answer at a moment where it always speaks (a look, an act, an answer, a stand,
/// an epilogue): its line.
pub(in crate::persona) fn read_told(answer: &Value) -> Result<Option<String>, StoryError> {
    match answer.get("line").and_then(Value::as_str).map(str::trim) {
        Some(line) if !line.is_empty() => Ok(Some(line.to_owned())),
        _ => Err(malformed(ALWAYS_NARRATED)),
    }
}
