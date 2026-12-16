//! Core data structures, request/reply contracts, errors, and pure story transforms.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use df_content::persona::PersonaSecret;
use df_content::persona::backfill::NarrativeGuidance;
use df_narrative::{
    CharacterBackstory, CharacterBond, PlotSteeringState, StoryEncounter, StoryGenre, StorySurprise,
};

use crate::dev_http::DevReply;
use crate::io_cause::IoCause;
use crate::persona::judge_route::JudgeRouteError;
use crate::persona::story_clues::Findings;
use crate::persona::story_present::Company;
use crate::persona::story_way::{PlayPhase, StoryWay};
use crate::persona::world_experience::WorldExperienceState;

/// The address of the route: POST a [`StoryRequest`] to plot, GET to read the stored plot.
pub(in crate::persona) const PERSONA_STORY: &str = "/dev/persona/story";

/// The address of the authoring route: POST an [`AuthorRequest`], a story written in the scenario.
pub(super) const PERSONA_STORY_AUTHOR: &str = "/dev/persona/story/author";

/// The address of the moves route: POST a [`MovesRequest`].
pub(super) const PERSONA_STORY_MOVES: &str = "/dev/persona/story/moves";

/// The address of the reset route: POST, with no body, to clear the run's play state.
pub(in crate::persona) const PERSONA_STORY_RESET: &str = "/dev/persona/story/reset";

/// The file the plot is kept in, in the persona folder of the playground.
pub(super) const STORY_FILE: &str = "story.json";

/// The file beside the plot that records the personas made for a story's own new characters:
/// each persona id with the title of the story it was made for.
pub(super) const STORY_MADE_FILE: &str = "story_made.json";

/// How many of the world's people a plot writer is offered to cast: a handful, so a story gets
/// people of its own and the same faces are not in every one.
pub(in crate::persona) const MAXIMUM_OFFERED_OTHERS: usize = 6;

pub(super) const OUTPUT_NAME: &str = "story";

/// The kinds of part a character may play across any story genre.
pub(super) const PARTS: [&str; 20] = [
    "accused",
    "framer",
    "accomplice",
    "witness",
    "guard",
    "judge",
    "ally",
    "bystander",
    "player",
    "lure",
    "schemer",
    "informant",
    "romantic_lead",
    "rival",
    "mentor",
    "patron",
    "host",
    "trickster",
    "wildcard",
    "antagonist",
];

/// How many times the plot writer is asked for a plot before the plot fails: a refused answer is
/// asked again with why.
pub(super) const PLOT_ASKS: usize = 3;

/// The parts nobody's id may carry: an id is shown to whoever learns the name (a `bought_guard`
/// tells everyone who knows him that he was bought).
pub(super) const HIDDEN_PARTS: [&str; 5] = ["framer", "accomplice", "lure", "schemer", "informant"];

/// A move put to everyone in the scene rather than to one character.
pub(in crate::persona) const ROOM: &str = "room";

/// The role of a player's hero in a story written in the scenario.
const PLAYER_ROLE: &str = "a hero of the party, played from a seat at the table";

/// The body of `POST /dev/persona/story/moves`: the scene whose beats get their moves.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MovesRequest {
    pub scene: String,
    /// Who is there: the ids in the scene's picture. Every move is made and put among them.
    pub present: Vec<String>,
    #[serde(default)]
    pub model: Option<String>,
}

/// The body of `POST /dev/persona/story`: what the story is about, the characters already in
/// it (persona ids), and the model to ask instead of the persona default.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryRequest {
    pub premise: String,
    pub cast: Vec<String>,
    /// The scene ids the story plays out over, in order.
    pub scenes: Vec<String>,
    /// The story is plotted for a table whose players sit at it: their heroes join at Start
    /// (`seat_heroes`), so the plot writes no character in the `player` part.
    #[serde(default)]
    pub seated: bool,
    /// When true, plot in two coherent passes: Pass 1 (story spine, cast backstories, bonds)
    /// followed by Pass 2 (scenes, evidence, beats, ways, encounters, foreshadowed surprises).
    #[serde(default)]
    pub two_pass: bool,
    #[serde(default)]
    pub model: Option<String>,
}

/// The body of `POST /dev/persona/story/author`: a story written in the scenario, in the shape the
/// storyteller answers (`story_schema`, a character's `new` left out: the host knows who has a
/// persona), and the players' heroes (persona ids), who take the `player` part.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorRequest {
    pub story: Value,
    pub players: Vec<String>,
}

/// One character's part in the story and all it will be told of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryCharacter {
    pub id: String,
    pub name: String,
    /// Whether the plot added them (a persona is generated for them when they enter a scene).
    #[serde(default)]
    pub new: bool,
    pub part: String,
    /// Who they are, for writing their persona.
    pub role: String,
    /// How they look to anyone, in one sentence the story's author wrote (apparent age, gender,
    /// build, hair, dress), naming nobody: every picture that draws them (a plate, a close-up, a
    /// prompt that finds them in one) describes them by it, ahead of their persona's job, so
    /// they look the same in each. Empty when the author gave none.
    #[serde(default)]
    pub look: String,
    pub guidance: NarrativeGuidance,
    /// Structured personal backstory (history, interests, values, sore spots) fed into persona
    /// generation and guided backfill so NPCs can hold natural personal conversation.
    #[serde(default)]
    pub backstory: CharacterBackstory,
    /// What they hide, who else knows it and what it takes to let it out: written into their
    /// persona's secrets by `apply`, so the persona engine keeps them.
    pub secrets: Vec<PersonaSecret>,
}

impl StoryCharacter {
    /// Whether a player plays them from a seat (the `player` part), not the storyteller.
    pub(crate) fn is_player(&self) -> bool {
        self.part == crate::persona::story_next::PLAYER
    }
}

/// Builds the [`StoryCharacter`] entry representing a seated player's hero.
pub(super) fn player_character(id: String, name: String) -> StoryCharacter {
    StoryCharacter {
        id,
        name,
        new: false,
        part: crate::persona::story_next::PLAYER.to_owned(),
        role: PLAYER_ROLE.to_owned(),
        look: String::new(),
        guidance: NarrativeGuidance::default(),
        backstory: CharacterBackstory::default(),
        secrets: Vec::new(),
    }
}

/// One scene of the story: where it is, what is in sight there and what threatens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryScene {
    pub id: String,
    pub place: String,
    /// The things in sight a camera can show (props, signs, clues in plain view), naming nobody.
    pub dressing: Vec<String>,
    /// What threatens there and how it shows itself before it strikes.
    pub danger: String,
    /// The background score while play is there (mood, pace, instruments), naming nobody.
    #[serde(default)]
    pub music: String,
}

/// A piece of evidence against the accused: what it is, who planted or bent it, and the flaw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryEvidence {
    pub id: String,
    pub what: String,
    pub planted_by: String,
    pub flaw: String,
    /// What anyone who looks at it closely sees, as it truly is (a false piece shows its tells),
    /// never what that proves: the thing on show, for everyone in a scene it is shown in.
    #[serde(default)]
    pub up_close: String,
    /// The pieces whose findings are needed to work out this one's flaw (ids of the story's
    /// evidence), so research builds on what was found; none when a careful look alone finds it.
    #[serde(default)]
    pub needs: Vec<String>,
}

/// One beat: the scene it belongs to, what happens and what it turns on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryBeat {
    pub id: String,
    pub scene: String,
    pub happens: String,
    pub turns_on: String,
    /// Who leads the beat and answers what is put to the room (empty until it is plotted).
    #[serde(default)]
    pub leads: String,
    #[serde(default)]
    pub moves: Vec<StoryMove>,
    /// The evidence on show in the beat (ids of the story's evidence), seen up close by anyone.
    #[serde(default)]
    pub exhibits: Vec<String>,
}

/// One move of a beat: who acts, and the goal they set out to do (never their words).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryMove {
    pub speaker: String,
    /// Whom the move is put to: a character's id, or [`ROOM`] for everyone there.
    #[serde(default)]
    pub to: String,
    pub goal: String,
}

/// The plotted story, checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Story {
    /// Dramatic genre of the story; defaults to [`StoryGenre::Mystery`] for legacy stored stories.
    #[serde(default)]
    pub genre: StoryGenre,
    pub title: String,
    /// What is said in the open: the charge, the rumour or the job offered.
    pub hook: String,
    /// What really happened: for tooling only, never a character's prompt.
    pub truth: String,
    pub culprit: String,
    pub motive: String,
    /// Concrete dramatic questions the epilogue should settle (falls back to genre defaults when
    /// empty for legacy stories).
    #[serde(default)]
    pub closing_questions: Vec<String>,
    pub scenes: Vec<StoryScene>,
    pub characters: Vec<StoryCharacter>,
    /// Prior relationships connecting characters in the cast.
    #[serde(default)]
    pub bonds: Vec<CharacterBond>,
    pub evidence: Vec<StoryEvidence>,
    pub beats: Vec<StoryBeat>,
    /// Active, playable encounters anchored to scenes or travel stages.
    #[serde(default)]
    pub encounters: Vec<StoryEncounter>,
    /// Foreshadowed surprises or twists with setup and reveal scenes.
    #[serde(default)]
    pub surprises: Vec<StorySurprise>,
    /// The way from each place to the next (`story_way`); none for a plot made before ways.
    #[serde(default)]
    pub ways: Vec<StoryWay>,
    /// The reference sheets of what has been looked at in play (`story_items`), so each thing is
    /// described and drawn the same way every time.
    #[serde(default)]
    pub items: Vec<StoryItem>,
    /// What the dungeon master has said at each place in play (`story_narrate`), oldest first, so
    /// each of its lines adds to the ones before.
    #[serde(default)]
    pub narration: Vec<StoryNarration>,
    /// The places where the danger has struck in play (`story_next`): once judged it stays
    /// struck, so it is never ordered to strike again.
    #[serde(default)]
    pub struck: Vec<String>,
    /// The places a story played from seats has been judged to have given what they offer
    /// (`story_next`): once judged a place stays served, and it is left when a player sets off
    /// (`story phase set_off=true`), never by a move of the game master's.
    #[serde(default)]
    pub served: Vec<String>,
    /// The secrets play has made revealable since the danger struck (`story_next`), which the
    /// line route lets out; none before.
    #[serde(default)]
    pub revealable: Option<Revealable>,
    /// What play has found of the evidence (`story_clues`): the host's record, which every story
    /// route reads.
    #[serde(default)]
    pub findings: Findings,
    /// Where play is (`story_way`): at a place or on the way; none until play has begun.
    #[serde(default)]
    pub phase: Option<PlayPhase>,
    /// Who is with the party beyond what the shown picture holds (`story_present`): who agreed
    /// to go on with it, and everyone at a place played on a stand-in picture.
    #[serde(default)]
    pub company: Company,
    /// Play-time plot-steering state (encounters, foreshadowed/sprung surprises, tension).
    #[serde(default)]
    pub steering: PlotSteeringState,
    /// Play-time `df-world` and `df-experience` state (logical clock, scheduled events, NPC
    /// locations, scene environmental conditions, seat spotlight activity/cooldowns, pacing).
    #[serde(default)]
    pub world_experience: WorldExperienceState,
}

impl Story {
    /// The look the author gave the character `id` ([`StoryCharacter::look`]), when they gave one.
    pub(crate) fn look_of(&self, id: &str) -> Option<&str> {
        self.characters
            .iter()
            .find(|character| character.id == id)
            .map(|character| character.look.as_str())
            .filter(|look| !look.is_empty())
    }

    /// Whether the story is played from seats: one of its players is a seat's hero
    /// (`seat_heroes`), a person at the table, not a persona the storyteller plays. Looking at
    /// the evidence is then the players' alone (`story_clues`, `story_next`).
    pub(crate) fn seated(&self) -> bool {
        self.characters.iter().any(|character| {
            character.is_player() && crate::seat::scenario::hero_of_persona(&character.id).is_some()
        })
    }
}

/// The reveal judge's reading of a place after its strike (`story_next`): kept with the findings
/// it was judged on, so it is asked again only when they change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revealable {
    /// The story's place it was judged at.
    pub place: String,
    /// How many findings (seen and worked out) it was judged on.
    pub findings: usize,
    /// The secrets whose reveal conditions hold.
    pub secrets: Vec<HeldSecret>,
}

/// One character's secret, by the character's id and the secret's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeldSecret {
    pub holder: String,
    pub secret: String,
}

/// A line the dungeon master said at one of the story's places.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryNarration {
    /// The place it was said at, or the stage of the way it was said on (`story_way`).
    pub place: String,
    pub line: String,
}

/// The reference sheet of one thing looked at in play: what it is called by its look and how it
/// looks, enough to describe or draw it the same way each time, naming nobody.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryItem {
    pub id: String,
    pub name: String,
    /// The story's place it is at.
    pub place: String,
    /// Its material, size, shape, colours, marks and wear, and what a close look shows.
    pub look: String,
    /// The piece of the plot's evidence it is, when it is one.
    #[serde(default)]
    pub evidence: Option<String>,
    /// The media library name of its first close-up, which later close-ups match.
    #[serde(default)]
    pub picture: Option<String>,
}

/// Why a plot request or answer is refused, or the stored plot cannot be had.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoryError {
    EmptyPremise,
    /// The scenes asked for are none, or not distinct plain ids.
    BadScenes,
    /// A cast id is not a stored persona.
    UnknownCast {
        id: String,
    },
    /// No plot is stored yet.
    NoStory,
    /// The stored personas could not be listed (their ids are needed to check new ones).
    PersonasUnreadable {
        reason: String,
    },
    Unreadable {
        cause: IoCause,
    },
    Unwritable {
        cause: IoCause,
    },
    MalformedAnswer {
        reason: String,
    },
}

impl std::fmt::Display for StoryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyPremise => formatter.write_str("the premise is empty"),
            Self::BadScenes => {
                formatter.write_str("scenes must be one or more distinct plain ids, in order")
            }
            Self::UnknownCast { id } => write!(formatter, "'{id}' has no persona"),
            Self::NoStory => formatter.write_str("no story is plotted yet (persona story plot)"),
            Self::PersonasUnreadable { reason } => {
                write!(
                    formatter,
                    "the stored personas could not be listed: {reason}"
                )
            }
            Self::Unreadable { cause } => write!(formatter, "the story could not be read: {cause}"),
            Self::Unwritable { cause } => write!(formatter, "the story could not be kept: {cause}"),
            Self::MalformedAnswer { reason } => write!(formatter, "malformed answer: {reason}"),
        }
    }
}

impl std::error::Error for StoryError {}

/// Why the story route refused: a judge route's refusal with the story's cause.
pub type StoryRouteError = JudgeRouteError<StoryError>;

/// The answer of the story route.
pub type StoryReply = DevReply<Story, StoryRouteError>;

pub(in crate::persona) fn malformed(reason: impl Into<String>) -> StoryError {
    StoryError::MalformedAnswer {
        reason: reason.into(),
    }
}

pub(super) fn bad(cause: StoryError) -> StoryRouteError {
    StoryRouteError::BadRequest { cause }
}

/// `story` with every character id it holds turned by `call` (into handles, or back to ids);
/// a move put to the room stays put to the room.
pub(in crate::persona) fn with_ids(mut story: Story, call: impl Fn(&str) -> String) -> Story {
    for character in &mut story.characters {
        character.id = call(&character.id);
        for secret in &mut character.secrets {
            for id in &mut secret.known_by {
                *id = call(id);
            }
        }
    }
    story.culprit = call(&story.culprit);
    for held in story
        .revealable
        .iter_mut()
        .flat_map(|kept| &mut kept.secrets)
    {
        held.holder = call(&held.holder);
    }
    for evidence in &mut story.evidence {
        evidence.planted_by = call(&evidence.planted_by);
    }
    for beat in &mut story.beats {
        // A beat not plotted yet leads with nobody (an empty id stays empty).
        if !beat.leads.is_empty() {
            beat.leads = call(&beat.leads);
        }
        for step in &mut beat.moves {
            step.speaker = call(&step.speaker);
            if step.to != ROOM {
                step.to = call(&step.to);
            }
        }
    }
    for bond in &mut story.bonds {
        bond.from = call(&bond.from);
        bond.to = call(&bond.to);
    }
    for encounter in &mut story.encounters {
        for participant in &mut encounter.participants {
            *participant = call(participant);
        }
    }
    for surprise in &mut story.surprises {
        for affected in &mut surprise.affected_characters {
            *affected = call(affected);
        }
    }
    story
}

/// `story` with a run's play state cleared: what was found, the narrator's lines, where the
/// danger struck, what it made revealable, where play is and who is with the party. The plot,
/// its ways and the reference sheets stay.
pub(in crate::persona) fn without_play(story: Story) -> Story {
    Story {
        narration: Vec::new(),
        struck: Vec::new(),
        served: Vec::new(),
        revealable: None,
        findings: Findings::default(),
        phase: None,
        company: Company::default(),
        steering: PlotSteeringState::default(),
        world_experience: WorldExperienceState::default(),
        ..story
    }
}

/// Replaces every player entry in `story` with `heroes` (`(id, name)`), without clearing play
/// state. Any prior player id that is no longer seated leaves `characters` and every reference
/// (who knows a secret, who leads a beat, a beat's moves, bonds, encounters, surprises); those
/// removed ids are returned for logging and runner-state cleanup.
pub(crate) fn replace_story_players(
    story: &mut Story,
    heroes: &[(String, String)],
    seated: impl Fn(&str) -> bool,
) -> Result<Vec<String>, StoryError> {
    // The players of a seated story are the seated heroes and nobody else: a player the plot
    // wrote (or a hero from an earlier save who is no longer seated) leaves with whatever names
    // them so the storyteller never asks a ghost hero to speak.
    let seating = !heroes.is_empty();
    let active: BTreeSet<&str> = heroes.iter().map(|(id, _)| id.as_str()).collect();
    let removed: Vec<String> = story
        .characters
        .iter()
        .filter(|character| {
            character.is_player()
                && seating
                && (!seated(&character.id) || !active.contains(character.id.as_str()))
        })
        .map(|character| character.id.clone())
        .collect();
    let gone = |id: &String| removed.contains(id);
    story
        .characters
        .retain(|character| !(character.is_player() && (seating || seated(&character.id))));
    for secret in story.characters.iter_mut().flat_map(|one| &mut one.secrets) {
        secret.known_by.retain(|id| !gone(id));
    }
    for beat in &mut story.beats {
        if gone(&beat.leads) {
            beat.leads.clear();
        }
        beat.moves
            .retain(|made| !gone(&made.speaker) && !gone(&made.to));
    }
    story
        .bonds
        .retain(|bond| !gone(&bond.from) && !gone(&bond.to));
    for encounter in &mut story.encounters {
        encounter.participants.retain(|id| !gone(id));
    }
    for surprise in &mut story.surprises {
        surprise.affected_characters.retain(|id| !gone(id));
    }
    if let Some((twice, _)) = heroes
        .iter()
        .find(|(id, _)| story.characters.iter().any(|seen| seen.id == *id))
    {
        return Err(malformed(format!(
            "'{twice}' is a player's hero and a character of the story"
        )));
    }
    story.characters.extend(
        heroes
            .iter()
            .map(|(id, name)| player_character(id.clone(), name.clone())),
    );
    Ok(removed)
}
