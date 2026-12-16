//! Command AST for the `persona` dev CLI verbs.

use std::path::PathBuf;

use df_content::persona::backfill::Gap;
use df_content::persona::{PersonaEdit, PersonaId};

use crate::persona::check::CheckCommand;
use crate::persona::converse::ConverseRequest;
use crate::persona::declare::DeclareCommand;
use crate::persona::frame::PieceCount;
use crate::persona::frame_watch::FrameOptions;
use crate::persona::intent::IntentCommand;
use crate::persona::options::Asking;
use crate::persona::perceive::cli::PerceiveCommand;
use crate::persona::request::{Audience, SayExpect};
use crate::persona::story_narrate::{Moment, Told};
use crate::persona::story_quest::{QuestPickRequest, RiddleRequest};

/// Whose personas a `persona generate` writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerateTarget {
    /// Every named character of the shown scene.
    All,
    Character(PersonaId),
}

/// A persona command of the dev CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonaCommand {
    /// List the stored personas.
    List,
    /// Show one persona to `audience`.
    Show { id: PersonaId, audience: Audience },
    /// Store the persona in the JSON file at `path`, which must be the persona `id`.
    Write { id: PersonaId, path: PathBuf },
    /// Apply edits to a stored persona.
    Edit {
        id: PersonaId,
        edits: Vec<PersonaEdit>,
    },
    /// Apply the edits in the JSON file at `path` (`{"edits": [...]}`) to a stored persona.
    EditFile { id: PersonaId, path: PathBuf },
    /// Delete a stored persona.
    Remove { id: PersonaId },
    /// Have the text service write personas.
    Generate {
        target: GenerateTarget,
        overwrite: bool,
        /// One character not in the shown scene (`unplaced=true`).
        unplaced: bool,
        hint: Option<String>,
        asking: Asking,
    },
    /// Have the text service word a line from a character, and cue it.
    Say {
        character: PersonaId,
        situation: String,
        model: Option<String>,
        speak: bool,
        recent: Vec<String>,
        asked_by: Option<String>,
        intent: Option<String>,
        /// Whether the line is the story's strike (`story next`'s `strike`).
        strike: bool,
        /// The line itself, spoken as written (`text=`).
        text: Option<String>,
        /// What the line is expected to do (`expect=inventory`), judged by a call of its own.
        expect: Option<SayExpect>,
        /// The secrets an earlier line for this was refused for letting out (`keep_back=`).
        keep_back: Vec<String>,
    },
    /// Have the text service write only the voice, expertise and packs of a stored persona.
    VoiceGenerate {
        id: PersonaId,
        model: Option<String>,
    },
    /// Have the text service write only the temperament and emotional triggers of a stored
    /// persona.
    TemperamentGenerate {
        id: PersonaId,
        model: Option<String>,
    },
    /// Show the live emotional state of a persona.
    State { id: PersonaId },
    /// Forget the live emotional state of a persona.
    StateReset { id: PersonaId },
    /// Set one emotion of a persona's live state by hand.
    StateSet {
        id: PersonaId,
        emotion: String,
        level: u8,
    },
    /// Set a persona's standing toward another character by hand.
    StateRapport {
        id: PersonaId,
        toward: String,
        rapport: i8,
    },
    /// Say whether a persona knows another character's name.
    StateKnows {
        id: PersonaId,
        toward: String,
        known: bool,
    },
    /// Have the characters of the shown scene talk to each other.
    Converse(ConverseRequest),
    /// Judge how much the picture would visibly change for some lines.
    Frame {
        picture: String,
        lines: Vec<String>,
        gate_percent: Option<u8>,
        model: Option<String>,
        /// How many of a thing a picture of the library shows, asked of the judge too.
        count: Option<PieceCount>,
    },
    /// Make frames for lines said elsewhere, read from standard input.
    Watch(FrameOptions),
    /// Inspect (`None`) or adjust (`Some(Some(secs))` / `Some(None)` reset) the scene-update timer.
    FrameEvery(Option<Option<u64>>),
    /// Plot the story behind a scene (the storyteller), with the personas already in it.
    StoryPlot {
        premise: String,
        cast: Vec<String>,
        /// The scenes the story plays out over, in order.
        scenes: Vec<String>,
        model: Option<String>,
    },
    /// Show the plotted story, the truth included (operator view).
    StoryShow,
    /// Clear the run's play state (findings, narration, strikes), keeping the plot and sheets.
    StoryReset,
    /// Whom a line said in the shown scene is directed at (the addressee judge).
    Addressed {
        speaker: PersonaId,
        line: String,
        recent: Vec<String>,
        intent: Option<String>,
        /// The line answers what was just put to its speaker.
        reply: bool,
        model: Option<String>,
    },
    /// Give every character of the plot in the shown scene its own guidance.
    StoryApply { model: Option<String> },
    /// The moves the plot gives a scene, as market-runner beats.
    StoryBeats { scene: String },
    /// The game master's next move where play is, from the lines said so far.
    StoryNext {
        place: String,
        recent: Vec<String>,
        /// The first move at the place.
        opening: bool,
        /// Who made the last move.
        after: Option<String>,
        /// The goal of the move before, when its speaker had no line for it.
        unplayed: Option<String>,
        /// How many of `recent` were said before play came to this place.
        arrived: usize,
        model: Option<String>,
    },
    /// A story written in the scenario, kept with the players' heroes in the `player` part.
    StoryAuthor { file: PathBuf, players: Vec<String> },
    /// Which offered quest a line takes up.
    QuestPick(QuestPickRequest),
    /// What a player means to do with a line in free roam, or the scene it is read against.
    Intent(IntentCommand),
    /// The riddle put to the party (`judging` false), or a line at the door judged against it.
    Riddle {
        request: RiddleRequest,
        judging: bool,
    },
    /// What a line said at a place found of the story's evidence.
    StoryClues {
        place: String,
        line: String,
        spell: Option<String>,
        look: bool,
        /// The thing in sight a look card named.
        thing: Option<String>,
        model: Option<String>,
    },
    /// The reference sheet of what is looked at at a place: kept, or designed now.
    StoryItem {
        place: String,
        subject: String,
        model: Option<String>,
    },
    /// Keep a close-up's picture on a reference sheet.
    StoryItemPicture { item: String, picture: String },
    /// Have the storyteller plot the ways between the stored story's places.
    StoryWays { model: Option<String> },
    /// Ask who of the stored story is at each of its places when the party comes to it.
    StoryPresent { model: Option<String> },
    /// The plate of a place could not be made: it plays on the stand-in picture.
    StoryStandIn {
        place: String,
        /// Why the plate could not be made: the image backend's cause key.
        cause: String,
        /// Who is at the place: persona ids, the party's heroes included.
        present: Vec<String>,
    },
    /// Who goes with the party, and the place played on a stand-in picture.
    StoryCompany,
    /// Show the story's ending on the shared screen and hold it until it has been read.
    StoryEnding {
        place: String,
        /// The narrator's closing word, when it gave one.
        epilogue: Option<String>,
    },
    /// Make a plate for every stage of the stored story's ways before play, and keep it there.
    StoryWayPlates {
        /// Who goes on the way: persona ids, located and named in each plate.
        party: Vec<String>,
        /// How the party looks going on together, as the beats' place lines describe them.
        looks: String,
    },
    /// What comes next: where play is, moved on when a stage of the way is served.
    StoryPhase {
        /// The lines said so far.
        recent: Vec<String>,
        /// How many of `recent` were said before play came where it is.
        arrived: usize,
        /// A player's move was read as setting off.
        set_off: bool,
        model: Option<String>,
    },
    /// The dungeon master's word at a moment of play at a place, or none when it keeps silent.
    StoryNarrate {
        place: String,
        moment: Moment,
        /// The lines said at the place so far.
        recent: Vec<String>,
        /// At a finding or a thing worked out: the pieces of evidence just found (ids).
        clues: Vec<String>,
        /// At a look or an act: the hero, what they did or looked toward, how a check came out
        /// and what the plate shows.
        told: Told,
        model: Option<String>,
    },
    /// Show a line of the dungeon master in its box, voiced when `speak` is asked.
    Narrate { text: String, speak: bool },
    /// Have the storyteller plot the moves of one scene of the stored story.
    StoryMoves {
        scene: String,
        model: Option<String>,
    },
    /// What a character sees on screen and thinks, one or several (`perceive`).
    Perceive(PerceiveCommand),
    /// The check judge, or a whole check on the TV (`check`).
    Check(CheckCommand),
    /// A character declares the action they are doing right now (`declare`).
    Declare(DeclareCommand),
    /// Show a picture the library already holds, without a watch (`show-picture`).
    ShowPicture {
        picture: String,
        room: String,
        caption: Option<String>,
        hold: u64,
    },
    /// Put a question to a character: coverage, backfill of gaps, then the line.
    Ask {
        character: PersonaId,
        question: String,
        backfill: bool,
        backfill_sync: bool,
        coverage: bool,
        speak: bool,
        situation: Option<String>,
        recent: Vec<String>,
        asked_by: Option<String>,
        /// The secrets an earlier answer to this was refused for letting out (`keep_back=`).
        keep_back: Vec<String>,
        asking: Asking,
    },
    /// Ask whether a persona holds enough to answer a question.
    Coverage {
        character: PersonaId,
        question: String,
        asking: Asking,
    },
    /// Fill gaps of a persona by adding detail.
    Backfill {
        character: PersonaId,
        gaps: Vec<Gap>,
        asking: Asking,
    },
    /// List the backfills committed to a persona.
    Backfills { id: PersonaId },
}
