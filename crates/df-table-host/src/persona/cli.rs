//! The `persona` verbs of the dev command line: their grammar, the request each sends, and the
//! text of each answer.
//!
//! Every verb that changes a stored persona (`set`, `add`, `drop`, `secret`, `behavior`,
//! `trigger`, `voice`, `expertise`, `edit`) builds `PersonaEdit` values and sends them to the one
//! edit route; the host
//! applies them all together or not at all. `write`, `generate`, `say`, `ask`, `coverage`,
//! `backfill` and `backfills` have routes of their own, and so has `voice <id> generate`. The
//! questions to the model share the
//! options of `options` (`model=`, the guidance keys). A mistake in a file given to `write` or
//! `edit` is found here before anything is sent, as the same typed `PersonaError` a route
//! answers, in a `DevError::Rejected`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Deserialize;

use df_content::persona::backfill::{FILLABLE, Gap, NarrativeGuidance};
use df_content::persona::{
    MAXIMUM_ID_CHARS, Persona, PersonaEdit, PersonaField, PersonaId, PublicPersona,
};

use super::converse::{ConverseRequest, DEFAULT_TURNS, MAXIMUM_TURNS, converse};
use super::edit_verbs::{
    parse_behavior, parse_emotion, parse_expertise, parse_secret, parse_state, parse_temperament,
    parse_trigger, parse_voice,
};
use super::emotion_routes::path as emotion_path;
use super::emotions::EmotionError;
use super::format::{
    format_answered, format_backfilled, format_backfills, format_covered, format_generation,
    format_list, format_owner, format_public, format_spoken, format_voice_generated,
};
use super::frame_watch::{
    DEFAULT_HOLD_SECONDS, DEFAULT_MAXIMUM_FRAMES, DEFAULT_REVEAL_HOLD_SECONDS, FrameOptions,
    MAXIMUM_PARALLEL_FRAMES, judge_frame, show_picture, watch_lines,
};
use super::options::{Asking, GUIDANCE_KEYS, GuidanceArgs, asking_from, take_options};
use super::request::{
    Answered, AskRequest, Audience, BackfillRecord, BackfillRequest, Backfilled, CastOutcome,
    CastRow, CoverageRequest, Covered, EditRequest, Edited, GenerateCastRequest, GenerateRequest,
    Generation, PersonaError, PersonaRemoved, PersonaReply, PersonaStored, PersonaSummary,
    RemoveRequest, SayExpect, SayRequest, Spoken, VoiceRequest,
};
use super::routes::{NarrateLine, Narrated, path};
use super::state_view::{
    SetEmotionRequest, SetKnownRequest, SetRapportRequest, StateTarget, StateView,
    TemperamentRequest, format_state,
};
use super::storage::{RESERVED_IDS, persona_id};
use super::story_narrate::{Moment, NarrateRequest, story_narration};
use crate::command::{CommandError, bad_choice};
use crate::dev::{DevError, ReplyError, read_text_file};
use crate::dev_client::{self, get_json, post_json};
use crate::dev_http::{DevReply, parse_body};
use crate::imagegen::MAXIMUM_NAME_CHARS;
use crate::imagegen::model::plain_name;
use crate::speech::format_voiced;

/// Every `persona` verb, for the unknown-verb refusal and the help.
pub const PERSONA_USAGE: &str = concat!(
    "persona [list] | persona show <id> [owner] | persona write <id> <file> | ",
    "persona set <id> <field> <text...> | persona add <id> <list-field> <text...> | ",
    "persona drop <id> <list-field> <index> | persona secret <id> add|drop ... | ",
    "persona behavior <id> add|drop ... | persona trigger <id> add|drop ... | ",
    "persona voice <id> set|add|drop|sample|pack|generate ... | ",
    "persona expertise <id> add|drop ... | ",
    "persona temperament <id> set|baseline|generate ... | ",
    "persona emotion <id> trigger add|drop ... | ",
    "persona state <id> [reset | set <emotion> <level> | rapport <toward> <-100..100> | ",
    "knows <toward> [true|false]] | ",
    "persona edit <id> <file.json> | persona generate <character|all> [overwrite=true|false] ",
    "[unplaced=true|false] [model=<name>] <guidance options> [hint <text...>] | ",
    "persona say <character> [model=<name>] [speak=true|false] [recent=<text>]... ",
    "[from=<id>] [intent=<text>] [strike=true|false] [text=<the line, spoken as written>] ",
    "[expect=inventory|attempt|said_inventory] ",
    "[keep_back=<secret id an earlier line was refused for>]... <situation...> | ",
    "persona check judge|run <character> [sheet=<file>] [stations=<file>] [station=<id>] ",
    "[action=<line>] [moment=player|narrator] [place=<words>] [sight=<words>]... ",
    "[checked=<kind>[:<ability>[:<skill>]]]... [intent=<kind>[:<ability>[:<skill>]]] ",
    "[model=<name>] [inspiration=<die>] [told=<line>] ",
    "[speak=true|false] | ",
    "persona declare <character> [model=<name>] [speak=true|false] [recent=<text>]... ",
    "[from=<id>] [text=<the declaration>] [doing=<what the picture shows>] ",
    "[uses=<item id>,<item id>...] [<situation...>] | ",
    "persona converse [turns=N] [opener=<character>] [speak=true|false] [pace=true|false] ",
    "[model=<name>] [frames=<name> <frame options>] [<topic...>] | ",
    "persona frame [gate=0-100] [model=<name>] [line=<text>]... ",
    "[count=<what> count_picture=<picture>] <what the picture shows...> | ",
    "persona watch frames=<name> <frame options> (lines '<speaker id> | <line>' on stdin) | ",
    "persona show-picture <picture> room=<picture> [caption=<text>] [hold=<seconds>] | ",
    "persona story plot [cast=<id>,<id>...] scenes=<id>,<id>... [model=<name>] <premise...> | ",
    "persona story show | persona story reset | persona story author players=<id>,.. <file> | ",
    "persona story apply [model=<name>] | persona story moves [model=<name>] <scene> | ",
    "persona story beats <scene> | persona story ways [model=<name>] | ",
    "persona story present [model=<name>] | ",
    "persona story stand-in <place> cause=<key> present=<id>,<id>... | persona story company | ",
    "persona story ending <place> [<the closing word...>] | ",
    "persona story way-plates party=<id>,<id>... <how the party looks...> | ",
    "persona story next [opening=true] [after=<id>] [unplayed=<goal>] [arrived=<n>] ",
    "[recent=<line>]... ",
    "[model=<name>] <place> | ",
    "persona story clues [spell=<what a spell cast there does>] [look=true|false] ",
    "[thing=<the thing a look card named>] [model=<name>] ",
    "<place> <line...> | ",
    "persona story item [model=<name>] <place> <what is looked at...> | ",
    "persona story item_picture <item> <picture> | ",
    "persona story narrate [recent=<line>]... [clue=<evidence id just found>]... ",
    "[hero=<id> deed=<line> [outcome=<words>] ",
    "[scene=<what the plate shows>] [sees=<what the hero sees on it>]... [way=<a way on>]... ",
    "[reads=true] [hero_look=<words>] [looks_into=<what is looked into>] [impossible=true] ",
    "[stays=true] [stance=<words>] [unanswered=true]] ",
    "[model=<name>] <place> arrival|found|worked_out|stalled|approach|look|act|answer|danger|",
    "stand|epilogue | ",
    "persona story phase [arrived=<n>] [set_off=true] [recent=<line>]... [model=<name>] | ",
    "persona narrate [speak=true|false] <text...> | ",
    "persona quest pick [recent=<line>]... [model=<name>] <speaker> <line...> | ",
    "persona riddle ask <riddle> | ",
    "persona riddle judge [recent=<line>]... [model=<name>] <riddle> <speaker> <line...> | ",
    "persona addressed <speaker> [recent=<text>]... [intent=<text>] [reply=true|false] ",
    "[model=<name>] <line...> | ",
    "persona intent scene <speaker> | persona intent [recent=<line>]... [way=<id>|<meaning>]... ",
    "[distance=<id>:<band>]... [approaching=<id>|<name>|<steps>] [picked=<id>] ",
    "[model=<name>] <speaker> <line...> | ",
    "persona perceive <who> [mode=glance|study] [picture=<name>] [focus=<id>] [recent=<text>]... ",
    "[scene=<words>] [vision=true|false] [model=<name>] | ",
    "persona perceive scene [who=<id>,<id>...] [mode=glance|study] [picture=<name>] ",
    "[recent=<text>]... [scene=<words>] [vision=true|false] [parallel=<n>] [model=<name>] | ",
    "persona thoughts <who> [limit=<n>] | ",
    "persona ask <character> [model=<name>] [backfill=true|false|sync] [coverage=true|false] ",
    "[speak=true|false] [situation=<text>] [recent=<text>]... [from=<id>] ",
    "[keep_back=<secret id an earlier answer was refused for>]... ",
    "<guidance options> <question...> | ",
    "persona coverage <character> [model=<name>] ",
    "<guidance options> <question...> | persona backfill <character> gap=<field>:<topic>... ",
    "[model=<name>] <guidance options> | persona backfills <id> | persona remove <id>",
);
/// The guidance options, as every command that takes them says them.
/// The guidance options, as every command that takes them says them.
pub const GUIDANCE_OPTIONS: &str = concat!(
    "guidance=<file.json> arc=<text> phase=<text> beat=<text> hook=<text>... thread=<text>... ",
    "establish=<text>... avoid=<text>... tone=<text> latitude=strict|guided|open note=<text>",
);
/// `persona show`: one persona, public or owner view.
pub const PERSONA_SHOW_USAGE: &str = "persona show <id> [owner]";
/// `persona write`: a persona from a JSON file, replacing the same id.
pub const PERSONA_WRITE_USAGE: &str = "persona write <id> <file>";
/// `persona set`: replace one text field.
pub const PERSONA_SET_USAGE: &str = "persona set <id> <field> <text...>";
/// `persona add`: add an entry to a list field.
pub const PERSONA_ADD_USAGE: &str = "persona add <id> <list-field> <text...>";
/// `persona drop`: remove an entry of a list field by index.
pub const PERSONA_DROP_USAGE: &str = "persona drop <id> <list-field> <index>";
/// `persona secret`: add (or replace) or drop a secret.
pub const PERSONA_SECRET_USAGE: &str = concat!(
    "persona secret <id> add <secret-id> [sensitivity=low|medium|high|critical] ",
    "[reveal=<condition>]... [known_by=<character>]... <text...> | ",
    "persona secret <id> drop <secret-id>",
);
/// `persona behavior`: add (or replace) or drop a behavior.
pub const PERSONA_BEHAVIOR_USAGE: &str = concat!(
    "persona behavior <id> add <behavior-id> [default=true] [style=<text>] <description...> | ",
    "persona behavior <id> drop <behavior-id>",
);
/// `persona trigger`: add (or replace) or drop a trigger.
pub const PERSONA_TRIGGER_USAGE: &str = concat!(
    "persona trigger <id> add <trigger-id> behavior=<behavior-id> [event=<key>] ",
    "<condition...> | persona trigger <id> drop <trigger-id>",
);
/// `persona voice`: change the voice, its packs, or have the text service write them.
pub const PERSONA_VOICE_USAGE: &str = concat!(
    "persona voice <id> set rhythm|address|deflection <text...> | ",
    "persona voice <id> add favored|never|tics|idioms|samples <text...> | ",
    "persona voice <id> drop favored|never|tics|idioms|samples <index> | ",
    "persona voice <id> sample add <text...> | persona voice <id> sample drop <index> | ",
    "persona voice <id> pack add|drop <pack-id> | persona voice <id> generate [model=<name>]",
);
/// `persona temperament`: set a number, set where an emotion rests, or have the text service write
/// the temperament and the emotional triggers.
pub const PERSONA_TEMPERAMENT_USAGE: &str = concat!(
    "persona temperament <id> set reactivity|patience|warmth|pride|decay_percent|",
    "attention_capacity|distractibility <0-100> | ",
    "persona temperament <id> baseline <emotion> <level> | ",
    "persona temperament <id> generate [model=<name>]",
);
/// `persona emotion`: add (or replace) or drop an emotional trigger.
pub const PERSONA_EMOTION_USAGE: &str = concat!(
    "persona emotion <id> trigger add <trigger-id> [state=<emotion>:<at_least>] ",
    "[set=<emotion>:<delta>]... [behavior=<id>] [event=]<statement...> | ",
    "persona emotion <id> trigger drop <trigger-id>",
);
/// `persona state`: show, reset or set by hand the live emotional state.
pub const PERSONA_STATE_USAGE: &str = concat!(
    "persona state <id> | persona state <id> reset | persona state <id> set <emotion> <level> | ",
    "persona state <id> rapport <toward> <-100..100> | ",
    "persona state <id> knows <toward> [true|false]"
);
/// `persona expertise`: add or drop what a character knows from their trade or life.
pub const PERSONA_EXPERTISE_USAGE: &str =
    "persona expertise <id> add <text...> | persona expertise <id> drop <index>";
/// `persona edit`: apply the edits of a JSON file.
pub const PERSONA_EDIT_USAGE: &str = "persona edit <id> <file.json>";
/// `persona generate`: have the text service write personas.
pub const PERSONA_GENERATE_USAGE: &str = concat!(
    "persona generate <character|all> [overwrite=true|false] [unplaced=true|false] ",
    "[model=<name>] <guidance options> [hint <text...>]",
);
/// `persona say`: a line from a character, cued on the scene.
pub const PERSONA_SAY_USAGE: &str = concat!(
    "persona say <character> [model=<name>] [speak=true|false] [recent=<text>]... [from=<id>] ",
    "[intent=<text>] [strike=true|false] [text=<the line, spoken as written>] ",
    "[expect=inventory|attempt|said_inventory] ",
    "[keep_back=<secret id an earlier line was refused for>]... <situation...>",
);
/// `persona converse`: the characters of the shown scene talk to each other.
pub const PERSONA_CONVERSE_USAGE: &str = concat!(
    "persona converse [turns=N] [opener=<character>] [speak=true|false] [pace=true|false] ",
    "[plate=<name>] [model=<name>] [with=<id>,<id>...] [events=<file of turn | what happens>] ",
    "[frames=<name> [gate=0-100] [scene=<what the picture shows>] ",
    "[edit=true|false] [edit_from=first|last] [hold=<seconds>] [insert_hold=<seconds>] ",
    "[max_frames=N] [parallel=1-4] ",
    "[judge_model=<name>]] [<topic...>]",
);
/// `persona frame`: how much the picture would visibly change for these lines.
pub const PERSONA_FRAME_USAGE: &str = concat!(
    "persona frame [gate=0-100] [model=<name>] [line=<text>]... ",
    "[count=<what> count_picture=<picture>] <what the picture shows...>"
);
/// `persona frame-every`: inspect or adjust the scheduled scene-update timer at runtime.
pub const PERSONA_FRAME_EVERY_USAGE: &str = "persona frame-every [<seconds>|off|reset]";
/// `persona show-picture`: a picture the library already holds, shown as it is for a while.
pub const PERSONA_SHOW_PICTURE_USAGE: &str = concat!(
    "persona show-picture <picture> room=<the picture the room goes back to> ",
    "[caption=<text>] [hold=<seconds> (10 by default)]"
);
/// `persona watch`: frames for lines said elsewhere, read from standard input.
pub const PERSONA_WATCH_USAGE: &str = concat!(
    "persona watch frames=<name> [gate=0-100] [scene=<what the picture shows>] ",
    "[edit=true|false] [edit_from=first|last] [hold=<seconds>] [insert_hold=<seconds>] ",
    "[max_frames=N (none by default)] [parallel=1-8 (8 by default)] [every=<seconds>] ",
    "[declare_hold=<seconds>] [refs_max=<N>] [place=<story place>] [judge_model=<name>], with ",
    "one '<speaker id> | <line>', '@focus [<item> | ]<text>', '@show <picture> | <caption> | ",
    "<seconds>' or '@declare <speaker id> | <json>' (printed by `persona declare`) per line of ",
    "standard input",
);
/// `persona addressed`: whom a line is directed at, and whether an answer is owed, by the
/// addressee judge.
pub const PERSONA_ADDRESSED_USAGE: &str = concat!(
    "persona addressed <speaker> [recent=<text>]... [intent=<text>] [reply=true|false] ",
    "[model=<name>] <line...>"
);
/// `persona story`: the storyteller plots the story behind a scene, and hands each character its
/// own guidance.
pub const PERSONA_STORY_USAGE: &str = concat!(
    "persona story plot [cast=<id>,<id>...] scenes=<id>,<id>... [model=<name>] <premise...> | ",
    "persona story show | persona story reset | persona story author players=<id>,.. <file> | ",
    "persona story apply [model=<name>] | persona story moves [model=<name>] <scene> | ",
    "persona story beats <scene> | persona story ways [model=<name>] | ",
    "persona story present [model=<name>] | ",
    "persona story stand-in <place> cause=<key> present=<id>,<id>... | persona story company | ",
    "persona story ending <place> [<the closing word...>] | ",
    "persona story way-plates party=<id>,<id>... <how the party looks...> | ",
    "persona story next [opening=true] [after=<id>] [unplayed=<goal>] [arrived=<n>] ",
    "[recent=<line>]... ",
    "[model=<name>] <place> | ",
    "persona story clues [spell=<what a spell cast there does>] [look=true|false] ",
    "[thing=<the thing a look card named>] [model=<name>] ",
    "<place> <line...> | ",
    "persona story item [model=<name>] <place> <what is looked at...> | ",
    "persona story item_picture <item> <picture> | ",
    "persona story narrate [recent=<line>]... [clue=<evidence id just found>]... ",
    "[hero=<id> deed=<line> [outcome=<words>] ",
    "[scene=<what the plate shows>] [sees=<what the hero sees on it>]... [way=<a way on>]... ",
    "[reads=true] [hero_look=<words>] [looks_into=<what is looked into>] [impossible=true] ",
    "[stays=true] [stance=<words>] [unanswered=true]] ",
    "[model=<name>] <place> arrival|found|worked_out|stalled|approach|look|act|answer|danger|",
    "stand|epilogue | ",
    "persona story phase [arrived=<n>] [set_off=true] [recent=<line>]... [model=<name>]",
);
/// `persona quest pick`: which offered quest a line takes up (Jev).
pub const PERSONA_QUEST_USAGE: &str =
    "persona quest pick [recent=<line>]... [model=<name>] <speaker> <line...>";
/// `persona riddle`: the riddle put to the party, and a line at the door judged against it (Jev).
/// `<riddle>` is one word: `<id>|<the door's words>|<answer id>|<the answer>|<clue,ids>`.
pub const PERSONA_RIDDLE_USAGE: &str = concat!(
    "persona riddle ask <riddle> | ",
    "persona riddle judge [recent=<line>]... [model=<name>] <riddle> <speaker> <line...>; ",
    "<riddle> is one word: <id>|<the door's words>|<answer id>|<the answer>|<clue,ids>"
);
/// `persona narrate`: a line of the dungeon master, shown in its box and voiced when asked.
pub const PERSONA_NARRATE_USAGE: &str = "persona narrate [speak=true|false] <text...>";
/// `persona ask`: coverage, backfill of gaps, then the line.
pub const PERSONA_ASK_USAGE: &str = concat!(
    "persona ask <character> [model=<name>] [backfill=true|false|sync] [coverage=true|false] ",
    "[speak=true|false] [situation=<text>] [recent=<text>]... [from=<id>] ",
    "[keep_back=<secret id an earlier answer was refused for>]... ",
    "<guidance options> <question...>",
);
/// `persona coverage`: whether the persona holds enough to answer.
pub const PERSONA_COVERAGE_USAGE: &str =
    "persona coverage <character> [model=<name>] <guidance options> <question...>";
/// `persona backfill`: fill named gaps by adding detail.
pub const PERSONA_BACKFILL_USAGE: &str =
    "persona backfill <character> gap=<field>:<topic>... [model=<name>] <guidance options>";
/// `persona backfills`: the record of what was added.
pub const PERSONA_BACKFILLS_USAGE: &str = "persona backfills <id>";
/// `persona remove`: delete a persona; its backfill record stays.
pub const PERSONA_REMOVE_USAGE: &str = "persona remove <id>";

/// The fields `persona set` replaces: the ones that are one text.
pub const TEXT_FIELDS: [PersonaField; 5] = [
    PersonaField::DisplayName,
    PersonaField::Job,
    PersonaField::SpeechStyle,
    PersonaField::Backstory,
    PersonaField::PrivateBackstory,
];
/// The fields `persona add` and `persona drop` change: the ones that are a list of entries.
pub const LIST_FIELDS: [PersonaField; 6] = [
    PersonaField::Personality,
    PersonaField::Motivations,
    PersonaField::Goals,
    PersonaField::Needs,
    PersonaField::Fears,
    PersonaField::Boundaries,
];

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
        count: Option<super::frame::PieceCount>,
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
    StoryAuthor {
        file: std::path::PathBuf,
        players: Vec<String>,
    },
    /// Which offered quest a line takes up.
    QuestPick(super::story_quest::QuestPickRequest),
    /// What a player means to do with a line in free roam, or the scene it is read against.
    Intent(super::intent::IntentCommand),
    /// The riddle put to the party (`judging` false), or a line at the door judged against it.
    Riddle {
        request: super::story_quest::RiddleRequest,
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
        told: super::story_narrate::Told,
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
    Perceive(super::perceive::cli::PerceiveCommand),
    /// The check judge, or a whole check on the TV (`check`).
    Check(super::check::CheckCommand),
    /// A character declares the action they are doing right now (`declare`).
    Declare(super::declare::DeclareCommand),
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

/// The file `persona edit` reads.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EditFile {
    edits: Vec<PersonaEdit>,
}

/// `word` as a persona id, or the refusal naming the rule.
pub(super) fn id_word(word: &str) -> Result<PersonaId, CommandError> {
    persona_id(word).map_err(|_| {
        bad_choice(
            "id",
            word,
            format!(
                "1 to {MAXIMUM_ID_CHARS} letters, digits, '-' or '_', and none of: {}",
                RESERVED_IDS.join(", ")
            ),
        )
    })
}

/// `word` as one of `allowed`, or the refusal listing them.
fn field_word(word: &str, allowed: &[PersonaField]) -> Result<PersonaField, CommandError> {
    PersonaField::from_key(word)
        .filter(|field| allowed.contains(field))
        .ok_or_else(|| {
            let keys: Vec<&str> = allowed.iter().map(|field| field.key()).collect();
            bad_choice("field", word, keys.join(", "))
        })
}

/// A command that edits `id` with `edits`.
pub(super) fn edit(id: &str, edits: Vec<PersonaEdit>) -> Result<PersonaCommand, CommandError> {
    Ok(PersonaCommand::Edit {
        id: id_word(id)?,
        edits,
    })
}

/// The text of `words` as one string, or `usage` when there is none.
pub(super) fn free_text(words: &[String], usage: &'static str) -> Result<String, CommandError> {
    if words.is_empty() {
        Err(CommandError::Usage(usage))
    } else {
        Ok(words.join(" "))
    }
}

pub(super) fn flag(key: &'static str, value: &str) -> Result<bool, CommandError> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(bad_choice(key, value, "true or false")),
    }
}

fn parse_generate(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let usage = || CommandError::Usage(PERSONA_GENERATE_USAGE);
    let [target, rest @ ..] = words else {
        return Err(usage());
    };
    let target = if target == "all" {
        GenerateTarget::All
    } else {
        GenerateTarget::Character(id_word(target)?)
    };
    let keys = [&["overwrite", "unplaced", "model"][..], &GUIDANCE_KEYS].concat();
    let (given, rest) = take_options(rest, &keys);
    let mut overwrite = false;
    for (_, value) in given.iter().filter(|(key, _)| *key == "overwrite") {
        overwrite = flag("overwrite", value)?;
    }
    let mut unplaced = false;
    for (_, value) in given.iter().filter(|(key, _)| *key == "unplaced") {
        unplaced = flag("unplaced", value)?;
    }
    if unplaced && target == GenerateTarget::All {
        return Err(usage());
    }
    let hint = match rest {
        [] => None,
        [word, text @ ..] if word == "hint" && !text.is_empty() => Some(text.join(" ")),
        _ => return Err(usage()),
    };
    Ok(PersonaCommand::Generate {
        target,
        overwrite,
        unplaced,
        hint,
        asking: asking_from(&given)?,
    })
}

/// The `recent=` lines and the `from=` speaker among `given`: the talk a line is said in.
fn talk_from(given: &[(&str, &str)]) -> Result<(Vec<String>, Option<String>), CommandError> {
    let recent = given
        .iter()
        .filter(|(key, _)| *key == "recent")
        .map(|(_, value)| (*value).to_owned())
        .collect();
    let mut asked_by = None;
    for (_, value) in given.iter().filter(|(key, _)| *key == "from") {
        if asked_by.replace((*value).to_owned()).is_some() {
            return Err(CommandError::DuplicateKey("from".to_owned()));
        }
    }
    Ok((recent, asked_by))
}

fn parse_say(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let [character, rest @ ..] = words else {
        return Err(CommandError::Usage(PERSONA_SAY_USAGE));
    };
    let (given, situation) = take_options(
        rest,
        &[
            "model",
            "speak",
            "recent",
            "from",
            "intent",
            "strike",
            "text",
            "expect",
            "keep_back",
        ],
    );
    let (recent, asked_by) = talk_from(&given)?;
    let text = given
        .iter()
        .find(|(key, _)| *key == "text")
        .map(|(_, value)| value.to_string());
    let (mut speak, mut strike) = (false, false);
    for (_, value) in given.iter().filter(|(key, _)| *key == "speak") {
        speak = flag("speak", value)?;
    }
    for (_, value) in given.iter().filter(|(key, _)| *key == "strike") {
        strike = flag("strike", value)?;
    }
    let mut expect = None;
    for (_, value) in given.iter().filter(|(key, _)| *key == "expect") {
        let expected = SayExpect::ALL
            .into_iter()
            .find(|expected| expected.key() == *value)
            .ok_or(CommandError::Usage(PERSONA_SAY_USAGE))?;
        if expect.replace(expected).is_some() {
            return Err(CommandError::DuplicateKey("expect".to_owned()));
        }
    }
    Ok(PersonaCommand::Say {
        character: id_word(character)?,
        situation: if text.is_some() {
            situation.join(" ")
        } else {
            free_text(situation, PERSONA_SAY_USAGE)?
        },
        model: asking_from(&given)?.model,
        speak,
        recent,
        asked_by,
        intent: given
            .iter()
            .find(|(key, _)| *key == "intent")
            .map(|(_, value)| value.to_string()),
        strike,
        text,
        expect,
        keep_back: kept_back(&given),
    })
}

/// The `keep_back=` options of a `persona say` or `persona ask`: the secrets an earlier line was
/// refused for letting out.
fn kept_back(given: &[(&str, &str)]) -> Vec<String> {
    given
        .iter()
        .filter(|(key, _)| *key == "keep_back")
        .map(|(_, id)| (*id).to_owned())
        .collect()
}

fn parse_narrate(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let (given, text) = take_options(words, &["speak"]);
    let mut speak = false;
    for (_, value) in &given {
        speak = flag("speak", value)?;
    }
    Ok(PersonaCommand::Narrate {
        text: free_text(text, PERSONA_NARRATE_USAGE)?,
        speak,
    })
}

fn parse_converse(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let (given, rest) = take_options(
        words,
        &[
            "turns",
            "opener",
            "speak",
            "pace",
            "plate",
            "model",
            "frames",
            "gate",
            "scene",
            "edit",
            "edit_from",
            "hold",
            "insert_hold",
            "max_frames",
            "judge_model",
            "with",
            "events",
            "parallel",
        ],
    );
    let mut turns = DEFAULT_TURNS;
    let (mut opener, mut plate, mut speak, mut pace) = (None, None, false, true);
    let frames = frame_options(&given)?;
    for (key, value) in &given {
        match *key {
            "turns" => {
                turns = value
                    .parse()
                    .ok()
                    .filter(|n| (1..=MAXIMUM_TURNS).contains(n))
                    .ok_or_else(|| {
                        bad_choice(
                            key,
                            value,
                            format!("a whole number from 1 to {MAXIMUM_TURNS}"),
                        )
                    })?;
            }
            "opener" => opener = Some(id_word(value)?.to_string()),
            "speak" => speak = flag("speak", value)?,
            "pace" => pace = flag("pace", value)?,
            "plate" => {
                if !plain_name(value) {
                    return Err(bad_choice(
                        key,
                        value,
                        format!(
                            "1 to {MAXIMUM_NAME_CHARS} letters, digits, '-' or '_', with no \
                             extension"
                        ),
                    ));
                }
                plate = Some((*value).to_owned());
            }
            _ => {}
        }
    }
    Ok(PersonaCommand::Converse(ConverseRequest {
        turns,
        opener,
        topic: (!rest.is_empty()).then(|| rest.join(" ")),
        model: asking_from(&given)?.model,
        speak,
        pace,
        plate,
        frames,
        with: given
            .iter()
            .find(|(key, _)| *key == "with")
            .map(|(_, ids)| {
                ids.split(',')
                    .map(|id| id_word(id.trim()).map(|id| id.to_string()))
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?
            .unwrap_or_default(),
        events: given
            .iter()
            .find(|(key, _)| *key == "events")
            .map(|(_, path)| PathBuf::from(path)),
    }))
}

/// The frame options of `persona converse`: none without `frames=`, and a frame option without it
/// is refused, so a typo never runs a talk without the frames it asked for.
fn frame_options(given: &[(&str, &str)]) -> Result<Option<FrameOptions>, CommandError> {
    let value = |key: &str| {
        given
            .iter()
            .find(|(seen, _)| *seen == key)
            .map(|(_, value)| *value)
    };
    let Some(name) = value("frames") else {
        if let Some((key, _)) = given.iter().find(|(key, _)| {
            matches!(
                *key,
                "gate"
                    | "scene"
                    | "edit"
                    | "edit_from"
                    | "hold"
                    | "insert_hold"
                    | "max_frames"
                    | "parallel"
                    | "judge_model"
            )
        }) {
            return Err(bad_choice(
                key,
                "without frames=",
                "frames=<name> with it".to_owned(),
            ));
        }
        return Ok(None);
    };
    if !plain_name(name) {
        return Err(bad_choice(
            "frames",
            name,
            format!("1 to {MAXIMUM_NAME_CHARS} letters, digits, '-' or '_'"),
        ));
    }
    let number = |key: &'static str, text: &str, most: u64| {
        text.parse::<u64>()
            .ok()
            .filter(|number| *number <= most)
            .ok_or_else(|| bad_choice(key, text, format!("a whole number from 0 to {most}")))
    };
    let gate_percent = value("gate")
        .map(|text| number("gate", text, 100))
        .transpose()?
        .map(|gate| u8::try_from(gate).unwrap_or(100));
    let hold = value("hold")
        .map(|text| number("hold", text, 3_600))
        .transpose()?
        .unwrap_or(DEFAULT_HOLD_SECONDS);
    let insert_hold = value("insert_hold")
        .map(|text| number("insert_hold", text, 3_600))
        .transpose()?;
    let maximum_frames = value("max_frames")
        .map(|text| number("max_frames", text, 100))
        .transpose()?
        .map_or(DEFAULT_MAXIMUM_FRAMES, |most| {
            u32::try_from(most).unwrap_or(DEFAULT_MAXIMUM_FRAMES)
        });
    let parallel = match value("parallel") {
        None => 1,
        Some(text) => text
            .parse::<usize>()
            .ok()
            .filter(|parallel| (1..=MAXIMUM_PARALLEL_FRAMES).contains(parallel))
            .ok_or_else(|| {
                bad_choice(
                    "parallel",
                    text,
                    format!("a whole number from 1 to {MAXIMUM_PARALLEL_FRAMES}"),
                )
            })?,
    };
    let from_last = match value("edit_from") {
        None | Some("first") => false,
        Some("last") => true,
        Some(other) => return Err(bad_choice("edit_from", other, "first or last".to_owned())),
    };
    Ok(Some(FrameOptions {
        name: name.to_owned(),
        gate_percent,
        scene: value("scene").map(str::to_owned),
        edit: value("edit")
            .map(|text| flag("edit", text))
            .transpose()?
            .unwrap_or(true),
        from_last,
        hold: Duration::from_secs(hold),
        insert_hold: insert_hold.map(Duration::from_secs),
        maximum_frames,
        parallel,
        judge_model: value("judge_model").map(str::to_owned),
        every: None,
        declare_hold: None,
        refs_max: None,
        place: None,
    }))
}

fn parse_frame(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let mut lines = Vec::new();
    let (mut gate_percent, mut model, mut rest) = (None, None, words);
    let (mut what, mut counted) = (None, None);
    while let Some((word, after)) = rest.split_first() {
        match word.split_once('=') {
            Some(("line", line)) => lines.push(line.to_owned()),
            Some(("count", text)) => what = Some(text.to_owned()),
            Some(("count_picture", picture)) => counted = Some(picture.to_owned()),
            Some(("model", name)) => model = Some(name.to_owned()),
            Some(("gate", text)) => {
                gate_percent = Some(
                    text.parse::<u8>()
                        .ok()
                        .filter(|gate| *gate <= 100)
                        .ok_or_else(|| {
                            bad_choice("gate", text, "a whole number from 0 to 100".to_owned())
                        })?,
                );
            }
            _ => break,
        }
        rest = after;
    }
    let count = match (what, counted) {
        (Some(what), Some(picture)) => Some(super::frame::PieceCount { picture, what }),
        (None, None) => None,
        _ => return Err(CommandError::Usage(PERSONA_FRAME_USAGE)),
    };
    if rest.is_empty() || lines.is_empty() {
        return Err(CommandError::Usage(PERSONA_FRAME_USAGE));
    }
    Ok(PersonaCommand::Frame {
        picture: rest.join(" "),
        lines,
        gate_percent,
        model,
        count,
    })
}

fn parse_addressed(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let [speaker, rest @ ..] = words else {
        return Err(CommandError::Usage(PERSONA_ADDRESSED_USAGE));
    };
    let (given, line) = take_options(rest, &["recent", "intent", "reply", "model"]);
    if line.is_empty() {
        return Err(CommandError::Usage(PERSONA_ADDRESSED_USAGE));
    }
    Ok(PersonaCommand::Addressed {
        speaker: id_word(speaker)?,
        line: line.join(" "),
        recent: given
            .iter()
            .filter(|(key, _)| *key == "recent")
            .map(|(_, value)| (*value).to_owned())
            .collect(),
        intent: given
            .iter()
            .find(|(key, _)| *key == "intent")
            .map(|(_, value)| (*value).to_owned()),
        reply: given
            .iter()
            .find(|(key, _)| *key == "reply")
            .map(|(_, value)| flag("reply", value))
            .transpose()?
            .unwrap_or(false),
        model: given
            .iter()
            .find(|(key, _)| *key == "model")
            .map(|(_, value)| (*value).to_owned()),
    })
}

/// `persona quest pick [recent=<line>]... [model=<name>] <speaker> <line...>`.
fn parse_quest(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let usage = || CommandError::Usage(PERSONA_QUEST_USAGE);
    let Some((verb, rest)) = words.split_first() else {
        return Err(usage());
    };
    let (given, rest) = take_options(rest, &["recent", "model"]);
    match (verb.as_str(), rest) {
        ("pick", [speaker, line @ ..]) if !line.is_empty() => Ok(PersonaCommand::QuestPick(
            super::story_quest::QuestPickRequest {
                speaker: id_word(speaker)?.to_string(),
                line: line.join(" "),
                recent: values_of(&given, "recent"),
                model: values_of(&given, "model").pop(),
            },
        )),
        _ => Err(usage()),
    }
}

/// Every value given for `key`, in order.
fn values_of(given: &[(&str, &str)], key: &str) -> Vec<String> {
    given
        .iter()
        .filter(|(seen, _)| *seen == key)
        .map(|(_, value)| (*value).to_owned())
        .collect()
}

/// A riddle written as one word: `<id>|<the door's words>|<answer id>|<the answer>|<clue,ids>`.
fn riddle_word(word: &str) -> Result<super::story_quest::Riddle, CommandError> {
    let fields: Vec<&str> = word.split('|').map(str::trim).collect();
    let [id, door, answer_id, answer, clues] = fields[..] else {
        return Err(CommandError::Usage(PERSONA_RIDDLE_USAGE));
    };
    Ok(super::story_quest::Riddle {
        id: id.to_owned(),
        door: door.to_owned(),
        answer_id: answer_id.to_owned(),
        answer: answer.to_owned(),
        clues: clues
            .split(',')
            .map(str::trim)
            .filter(|clue| !clue.is_empty())
            .map(str::to_owned)
            .collect(),
    })
}

/// `persona riddle ask <riddle>` and `persona riddle judge [recent=..].. [model=..] <riddle>
/// <speaker> <line...>`.
fn parse_riddle(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let usage = || CommandError::Usage(PERSONA_RIDDLE_USAGE);
    let Some((verb, rest)) = words.split_first() else {
        return Err(usage());
    };
    let (given, rest) = take_options(rest, &["recent", "model"]);
    match (verb.as_str(), rest) {
        ("ask", [riddle]) if given.is_empty() => Ok(PersonaCommand::Riddle {
            request: super::story_quest::RiddleRequest {
                riddle: riddle_word(riddle)?,
                speaker: None,
                line: None,
                recent: Vec::new(),
                model: None,
            },
            judging: false,
        }),
        ("judge", [riddle, speaker, line @ ..]) if !line.is_empty() => Ok(PersonaCommand::Riddle {
            request: super::story_quest::RiddleRequest {
                riddle: riddle_word(riddle)?,
                speaker: Some(id_word(speaker)?.to_string()),
                line: Some(line.join(" ")),
                recent: values_of(&given, "recent"),
                model: values_of(&given, "model").pop(),
            },
            judging: true,
        }),
        _ => Err(usage()),
    }
}

fn parse_story(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let Some((verb, rest)) = words.split_first() else {
        return Err(CommandError::Usage(PERSONA_STORY_USAGE));
    };
    let (given, rest) = take_options(
        rest,
        &[
            "cast",
            "scenes",
            "recent",
            "after",
            "arrived",
            "opening",
            "set_off",
            "unplayed",
            "model",
            "party",
            "players",
            "spell",
            "look",
            "thing",
            "hero",
            "deed",
            "outcome",
            "scene",
            "sees",
            "way",
            "reads",
            "hero_look",
            "looks_into",
            "impossible",
            "stays",
            "stance",
            "unanswered",
            "clue",
            "cause",
            "present",
        ],
    );
    // A verb takes only its own options: one it does not take is refused, never ignored.
    let only = |allowed: &[&str]| given.iter().all(|(key, _)| allowed.contains(key));
    let plain = |word: &str| id_word(word).map(|id| id.to_string());
    let value = |key: &str| {
        given
            .iter()
            .find(|(seen, _)| *seen == key)
            .map(|(_, value)| (*value).to_owned())
    };
    // Every value of a repeated option (`recent=`), as given.
    let all = |key: &str| {
        given
            .iter()
            .filter(|(seen, _)| *seen == key)
            .map(|(_, value)| (*value).to_owned())
            .collect::<Vec<_>>()
    };
    // A comma list of plain ids (`cast=`, `scenes=`, `party=`).
    let ids = |key: &str| {
        value(key)
            .map(|ids| {
                ids.split(',')
                    .map(|id| id_word(id.trim()).map(|id| id.to_string()))
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()
            .map(Option::unwrap_or_default)
    };
    match (verb.as_str(), rest.is_empty()) {
        ("plot", false) if only(&["cast", "scenes", "model"]) => Ok(PersonaCommand::StoryPlot {
            premise: rest.join(" "),
            cast: ids("cast")?,
            scenes: ids("scenes")?,
            model: value("model"),
        }),
        ("show", true) if given.is_empty() => Ok(PersonaCommand::StoryShow),
        ("reset", true) if given.is_empty() => Ok(PersonaCommand::StoryReset),
        ("apply", true) if only(&["model"]) => Ok(PersonaCommand::StoryApply {
            model: value("model"),
        }),
        ("beats", false) if given.is_empty() && rest.len() == 1 => Ok(PersonaCommand::StoryBeats {
            scene: plain(&rest[0])?,
        }),
        ("moves", false) if rest.len() == 1 && only(&["model"]) => Ok(PersonaCommand::StoryMoves {
            scene: plain(&rest[0])?,
            model: value("model"),
        }),
        ("next", false)
            if rest.len() == 1
                && only(&["recent", "after", "arrived", "opening", "unplayed", "model"]) =>
        {
            Ok(PersonaCommand::StoryNext {
                place: plain(&rest[0])?,
                recent: all("recent"),
                opening: value("opening")
                    .map(|text| flag("opening", &text))
                    .transpose()?
                    .unwrap_or(false),
                after: value("after").map(|id| plain(&id)).transpose()?,
                unplayed: value("unplayed"),
                arrived: value("arrived")
                    .map(|text| {
                        text.parse::<usize>()
                            .map_err(|_| bad_choice("arrived", &text, "a whole number"))
                    })
                    .transpose()?
                    .unwrap_or(0),
                model: value("model"),
            })
        }
        ("author", false) if rest.len() == 1 && only(&["players"]) => {
            Ok(PersonaCommand::StoryAuthor {
                file: std::path::PathBuf::from(&rest[0]),
                players: ids("players")?,
            })
        }
        ("clues", false) if rest.len() >= 2 && only(&["model", "spell", "look", "thing"]) => {
            Ok(PersonaCommand::StoryClues {
                place: plain(&rest[0])?,
                line: rest[1..].join(" "),
                spell: value("spell"),
                look: value("look")
                    .map(|text| flag("look", &text))
                    .transpose()?
                    .unwrap_or(false),
                thing: value("thing"),
                model: value("model"),
            })
        }
        ("item", false) if rest.len() >= 2 && only(&["model"]) => Ok(PersonaCommand::StoryItem {
            place: plain(&rest[0])?,
            subject: rest[1..].join(" "),
            model: value("model"),
        }),
        ("item_picture", false) if rest.len() == 2 && given.is_empty() => {
            Ok(PersonaCommand::StoryItemPicture {
                item: plain(&rest[0])?,
                picture: rest[1].clone(),
            })
        }
        ("ways", true) if only(&["model"]) => Ok(PersonaCommand::StoryWays {
            model: value("model"),
        }),
        ("present", true) if only(&["model"]) => Ok(PersonaCommand::StoryPresent {
            model: value("model"),
        }),
        ("stand-in", false)
            if rest.len() == 1 && only(&["cause", "present"]) && value("cause").is_some() =>
        {
            Ok(PersonaCommand::StoryStandIn {
                place: plain(&rest[0])?,
                cause: value("cause").unwrap_or_default(),
                present: ids("present")?,
            })
        }
        ("company", true) if given.is_empty() => Ok(PersonaCommand::StoryCompany),
        ("ending", false) if given.is_empty() => Ok(PersonaCommand::StoryEnding {
            place: plain(&rest[0])?,
            epilogue: (rest.len() > 1).then(|| rest[1..].join(" ")),
        }),
        ("way-plates", false) if only(&["party"]) && value("party").is_some() => {
            Ok(PersonaCommand::StoryWayPlates {
                party: ids("party")?,
                looks: rest.join(" "),
            })
        }
        ("phase", true) if only(&["recent", "arrived", "set_off", "model"]) => {
            Ok(PersonaCommand::StoryPhase {
                recent: all("recent"),
                set_off: value("set_off")
                    .map(|text| flag("set_off", &text))
                    .transpose()?
                    .unwrap_or(false),
                arrived: value("arrived")
                    .map(|text| {
                        text.parse::<usize>()
                            .map_err(|_| bad_choice("arrived", &text, "a whole number"))
                    })
                    .transpose()?
                    .unwrap_or(0),
                model: value("model"),
            })
        }
        ("narrate", false)
            if rest.len() == 2
                && only(&[
                    "recent",
                    "clue",
                    "model",
                    "hero",
                    "deed",
                    "outcome",
                    "scene",
                    "sees",
                    "way",
                    "reads",
                    "hero_look",
                    "looks_into",
                    "impossible",
                    "stays",
                    "stance",
                    "unanswered",
                    "arrival",
                ]) =>
        {
            Ok(PersonaCommand::StoryNarrate {
                place: plain(&rest[0])?,
                moment: Moment::from_key(&rest[1]).ok_or_else(|| {
                    bad_choice(
                        "moment",
                        &rest[1],
                        "arrival, found, worked_out, stalled, approach, look, act, answer, danger, \
                         stand or epilogue",
                    )
                })?,
                recent: all("recent"),
                clues: all("clue")
                    .iter()
                    .map(|id| plain(id))
                    .collect::<Result<_, _>>()?,
                told: super::story_narrate::Told {
                    hero: value("hero").map(|hero| plain(&hero)).transpose()?,
                    deed: value("deed"),
                    outcome: value("outcome"),
                    scene: value("scene"),
                    seen: all("sees"),
                    ways: all("way"),
                    reads: value("reads").as_deref() == Some("true"),
                    hero_look: value("hero_look"),
                    looks_into: value("looks_into"),
                    impossible: value("impossible").as_deref() == Some("true"),
                    stays: value("stays").as_deref() == Some("true"),
                    stance: value("stance"),
                    unanswered: value("unanswered").as_deref() == Some("true"),
                    arrival: value("arrival").as_deref() == Some("true"),
                },
                model: value("model"),
            })
        }
        _ => Err(CommandError::Usage(PERSONA_STORY_USAGE)),
    }
}

/// `persona frame-every [<seconds>|off|reset]`.
fn parse_frame_every(words: &[String]) -> Result<PersonaCommand, CommandError> {
    match words {
        [] => Ok(PersonaCommand::FrameEvery(None)),
        [value] if value == "off" => Ok(PersonaCommand::FrameEvery(Some(Some(0)))),
        [value] if value == "reset" || value == "default" => {
            Ok(PersonaCommand::FrameEvery(Some(None)))
        }
        [value] => {
            let seconds = value.parse::<u64>().map_err(|_| {
                bad_choice("every", value, "a whole number of seconds, off, or reset")
            })?;
            Ok(PersonaCommand::FrameEvery(Some(Some(seconds))))
        }
        _ => Err(CommandError::Usage(PERSONA_FRAME_EVERY_USAGE)),
    }
}

/// `persona show-picture <picture> room=<the picture the room goes back to> [caption=<text>]
/// [hold=<seconds>]`.
fn parse_show_picture(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let usage = || CommandError::Usage(PERSONA_SHOW_PICTURE_USAGE);
    let [picture, rest @ ..] = words else {
        return Err(usage());
    };
    let (given, left) = take_options(rest, &["room", "caption", "hold"]);
    let value = |key: &str| {
        given
            .iter()
            .find(|(seen, _)| *seen == key)
            .map(|(_, value)| (*value).to_owned())
    };
    let hold = value("hold")
        .map(|text| {
            text.parse::<u64>()
                .ok()
                .filter(|seconds| *seconds <= 3_600)
                .ok_or_else(|| {
                    bad_choice("hold", &text, "a whole number from 0 to 3600".to_owned())
                })
        })
        .transpose()?
        .unwrap_or(DEFAULT_REVEAL_HOLD_SECONDS);
    match (value("room"), left.is_empty()) {
        (Some(room), true) => Ok(PersonaCommand::ShowPicture {
            picture: picture.clone(),
            room,
            caption: value("caption"),
            hold,
        }),
        _ => Err(usage()),
    }
}

fn parse_watch(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let (given, rest) = take_options(
        words,
        &[
            "frames",
            "gate",
            "scene",
            "edit",
            "edit_from",
            "hold",
            "insert_hold",
            "max_frames",
            "judge_model",
            "parallel",
            "every",
            "declare_hold",
            "refs_max",
            "place",
        ],
    );
    let (Some(mut options), true) = (frame_options(&given)?, rest.is_empty()) else {
        return Err(CommandError::Usage(PERSONA_WATCH_USAGE));
    };
    if let Some((_, place)) = given.iter().find(|(key, _)| *key == "place") {
        options.place = Some(id_word(place)?.to_string());
    }
    if let Some((_, text)) = given.iter().find(|(key, _)| *key == "every") {
        let every = text
            .parse::<u64>()
            .ok()
            .filter(|seconds| *seconds <= 3_600)
            .ok_or_else(|| bad_choice("every", text, "a whole number from 0 to 3600".to_owned()))?;
        options = options.with_every(Duration::from_secs(every));
    }
    if let Some((_, text)) = given.iter().find(|(key, _)| *key == "refs_max") {
        let maximum = text
            .parse::<usize>()
            .ok()
            .filter(|maximum| (1..=64).contains(maximum))
            .ok_or_else(|| {
                bad_choice("refs_max", text, "a whole number from 1 to 64".to_owned())
            })?;
        options = options.with_refs_max(maximum);
    }
    if let Some((_, text)) = given.iter().find(|(key, _)| *key == "declare_hold") {
        let hold = text
            .parse::<u64>()
            .ok()
            .filter(|seconds| *seconds <= 3_600)
            .ok_or_else(|| {
                bad_choice(
                    "declare_hold",
                    text,
                    "a whole number from 0 to 3600".to_owned(),
                )
            })?;
        options = options.with_declare_hold(Duration::from_secs(hold));
    }
    // The watch makes frames for as long as it runs, unless `max_frames=` caps them, and as many
    // at once as a plate every `every` needs, unless `parallel=` says fewer.
    if !given.iter().any(|(key, _)| *key == "max_frames") {
        options.maximum_frames = u32::MAX;
    }
    if !given.iter().any(|(key, _)| *key == "parallel") {
        options.parallel = MAXIMUM_PARALLEL_FRAMES;
    }
    Ok(PersonaCommand::Watch(options))
}

fn parse_ask(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let [character, rest @ ..] = words else {
        return Err(CommandError::Usage(PERSONA_ASK_USAGE));
    };
    let keys = [
        &[
            "model",
            "backfill",
            "coverage",
            "speak",
            "situation",
            "recent",
            "from",
            "keep_back",
        ][..],
        &GUIDANCE_KEYS,
    ]
    .concat();
    let (given, question) = take_options(rest, &keys);
    let (recent, asked_by) = talk_from(&given)?;
    let (mut backfill, mut backfill_sync, mut coverage, mut speak) = (true, false, false, false);
    let mut situation = None;
    for &(key, value) in &given {
        match key {
            "backfill" if value == "sync" => backfill_sync = true,
            "backfill" => backfill = flag("backfill", value)?,
            "coverage" => coverage = flag("coverage", value)?,
            "speak" => speak = flag("speak", value)?,
            "situation" => situation = Some(value.to_owned()),
            _ => {}
        }
    }
    Ok(PersonaCommand::Ask {
        character: id_word(character)?,
        question: free_text(question, PERSONA_ASK_USAGE)?,
        backfill,
        backfill_sync,
        coverage,
        speak,
        situation,
        recent,
        asked_by,
        keep_back: kept_back(&given),
        asking: asking_from(&given)?,
    })
}

fn parse_coverage(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let [character, rest @ ..] = words else {
        return Err(CommandError::Usage(PERSONA_COVERAGE_USAGE));
    };
    let keys = [&["model"][..], &GUIDANCE_KEYS].concat();
    let (given, question) = take_options(rest, &keys);
    Ok(PersonaCommand::Coverage {
        character: id_word(character)?,
        question: free_text(question, PERSONA_COVERAGE_USAGE)?,
        asking: asking_from(&given)?,
    })
}

/// `field:topic` as a gap, or the refusal listing the fields a backfill can fill.
fn gap_word(word: &str) -> Result<Gap, CommandError> {
    let fillable = || {
        let keys: Vec<&str> = FILLABLE.iter().map(|field| field.key()).collect();
        keys.join(", ")
    };
    let (field, topic) = word
        .split_once(':')
        .filter(|(_, topic)| !topic.trim().is_empty())
        .ok_or_else(|| bad_choice("gap", word, "<field>:<topic>"))?;
    let field = PersonaField::from_key(field)
        .filter(|field| FILLABLE.contains(field))
        .ok_or_else(|| bad_choice("gap field", field, fillable()))?;
    Ok(Gap {
        field,
        topic: topic.to_owned(),
        filled: None,
    })
}

fn parse_backfill(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let [character, rest @ ..] = words else {
        return Err(CommandError::Usage(PERSONA_BACKFILL_USAGE));
    };
    let keys = [&["gap", "model"][..], &GUIDANCE_KEYS].concat();
    let (given, rest) = take_options(rest, &keys);
    if !rest.is_empty() {
        return Err(CommandError::Usage(PERSONA_BACKFILL_USAGE));
    }
    let gaps = given
        .iter()
        .filter(|(key, _)| *key == "gap")
        .map(|(_, value)| gap_word(value))
        .collect::<Result<Vec<_>, _>>()?;
    if gaps.is_empty() {
        return Err(CommandError::Usage(PERSONA_BACKFILL_USAGE));
    }
    Ok(PersonaCommand::Backfill {
        character: id_word(character)?,
        gaps,
        asking: asking_from(&given)?,
    })
}

/// Reads the words after `persona`.
pub fn parse(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let Some((verb, rest)) = words.split_first() else {
        return Ok(PersonaCommand::List);
    };
    match (verb.as_str(), rest) {
        ("list", []) => Ok(PersonaCommand::List),
        ("show", [id]) => Ok(PersonaCommand::Show {
            id: id_word(id)?,
            audience: Audience::Public,
        }),
        ("show", [id, owner]) if owner == "owner" => Ok(PersonaCommand::Show {
            id: id_word(id)?,
            audience: Audience::Owner,
        }),
        ("show", _) => Err(CommandError::Usage(PERSONA_SHOW_USAGE)),
        ("write", [id, file]) => Ok(PersonaCommand::Write {
            id: id_word(id)?,
            path: PathBuf::from(file),
        }),
        ("write", _) => Err(CommandError::Usage(PERSONA_WRITE_USAGE)),
        ("set", [id, field, text @ ..]) if !text.is_empty() => edit(
            id,
            vec![PersonaEdit::SetText {
                field: field_word(field, &TEXT_FIELDS)?,
                text: text.join(" "),
            }],
        ),
        ("set", _) => Err(CommandError::Usage(PERSONA_SET_USAGE)),
        ("add", [id, field, text @ ..]) if !text.is_empty() => edit(
            id,
            vec![PersonaEdit::AddEntry {
                field: field_word(field, &LIST_FIELDS)?,
                text: text.join(" "),
            }],
        ),
        ("add", _) => Err(CommandError::Usage(PERSONA_ADD_USAGE)),
        ("drop", [id, field, index]) => edit(
            id,
            vec![PersonaEdit::RemoveEntry {
                field: field_word(field, &LIST_FIELDS)?,
                index: index
                    .parse()
                    .map_err(|_| bad_choice("index", index, "a whole number from 0"))?,
            }],
        ),
        ("drop", _) => Err(CommandError::Usage(PERSONA_DROP_USAGE)),
        ("secret", rest) => parse_secret(rest),
        ("behavior", rest) => parse_behavior(rest),
        ("trigger", rest) => parse_trigger(rest),
        ("voice", rest) => parse_voice(rest),
        ("expertise", rest) => parse_expertise(rest),
        ("temperament", rest) => parse_temperament(rest),
        ("emotion", rest) => parse_emotion(rest),
        ("state", rest) => parse_state(rest),
        ("edit", [id, file]) => Ok(PersonaCommand::EditFile {
            id: id_word(id)?,
            path: PathBuf::from(file),
        }),
        ("edit", _) => Err(CommandError::Usage(PERSONA_EDIT_USAGE)),
        ("generate", rest) => parse_generate(rest),
        ("say", rest) => parse_say(rest),
        ("narrate", rest) => parse_narrate(rest),
        ("ask", rest) => parse_ask(rest),
        ("coverage", rest) => parse_coverage(rest),
        ("backfill", rest) => parse_backfill(rest),
        ("backfills", [id]) => Ok(PersonaCommand::Backfills { id: id_word(id)? }),
        ("backfills", _) => Err(CommandError::Usage(PERSONA_BACKFILLS_USAGE)),
        ("converse", words) => parse_converse(words),
        ("frame", words) => parse_frame(words),
        ("frame-every", words) => parse_frame_every(words),
        ("watch", words) => parse_watch(words),
        ("story", words) => parse_story(words),
        ("quest", words) => parse_quest(words),
        ("riddle", words) => parse_riddle(words),
        ("addressed", words) => parse_addressed(words),
        ("intent", words) => super::intent::parse_intent(words).map(PersonaCommand::Intent),
        ("perceive", words) => {
            super::perceive::cli::parse_perceive(words).map(PersonaCommand::Perceive)
        }
        ("thoughts", words) => {
            super::perceive::cli::parse_thoughts(words).map(PersonaCommand::Perceive)
        }
        ("declare", words) => super::declare::parse_declare(words).map(PersonaCommand::Declare),
        ("check", words) => super::check::cli::parse_check(words).map(PersonaCommand::Check),
        ("show-picture", words) => parse_show_picture(words),
        ("remove", [id]) => Ok(PersonaCommand::Remove { id: id_word(id)? }),
        ("remove", _) => Err(CommandError::Usage(PERSONA_REMOVE_USAGE)),
        _ => Err(CommandError::Usage(PERSONA_USAGE)),
    }
}

/// A refusal found by the command line itself, as the failure a route's refusal would be.
fn refused(error: PersonaError) -> DevError {
    DevError::Rejected {
        message: error.to_string(),
        error: ReplyError::Persona(error),
    }
}

/// The value of a persona reply, or its refusal (the typed `PersonaError`) as the command's
/// failure.
pub(super) fn reply_value<T>(reply: PersonaReply<T>) -> Result<T, DevError> {
    dev_client::reply_value(reply)
}

/// The value of an emotion route's reply, or its refusal (the typed `EmotionError`) as the
/// command's failure.
fn emotion_value<T>(reply: DevReply<T, EmotionError>) -> Result<T, DevError> {
    dev_client::reply_value(reply)
}

/// The address of one persona's view for `audience`.
fn show_path(id: &PersonaId, audience: Audience) -> String {
    format!(
        "{}?audience={}",
        path::PERSONA_ONE.replace("{id}", id.as_str()),
        audience.key()
    )
}

/// The persona in the JSON `text`, which must be the persona `id`.
fn persona_of_file(id: &PersonaId, text: &str) -> Result<Persona, PersonaError> {
    let persona: Persona = parse_body(text.as_bytes())?;
    if persona.id() == id {
        Ok(persona)
    } else {
        Err(PersonaError::IdMismatch {
            expected: id.to_string(),
            found: persona.id().to_string(),
        })
    }
}

async fn write_file(port: u16, id: &PersonaId, file: &Path) -> Result<String, DevError> {
    let text = read_text_file(file).await?;
    let persona = persona_of_file(id, &text).map_err(refused)?;
    let stored: PersonaStored = reply_value(post_json(port, path::PERSONA, &persona).await?)?;
    Ok(format!(
        "ok {} {}: {}, {}",
        if stored.replaced {
            "replaced"
        } else {
            "created"
        },
        stored.persona.id,
        stored.persona.display_name,
        stored.persona.job
    ))
}

/// Sends `edits` to the edit route and tells what came of them.
pub(super) async fn send_edits(
    port: u16,
    id: &PersonaId,
    edits: Vec<PersonaEdit>,
) -> Result<String, DevError> {
    let count = edits.len();
    let request = EditRequest {
        id: id.to_string(),
        edits,
    };
    let edited: Edited = reply_value(post_json(port, path::PERSONA_EDIT, &request).await?)?;
    Ok(format!(
        "ok edited {id} ({count} edit{}, {})",
        if count == 1 { "" } else { "s" },
        if edited.changed {
            "changed"
        } else {
            "unchanged"
        }
    ))
}

async fn edit_file(port: u16, id: &PersonaId, file: &Path) -> Result<String, DevError> {
    let text = read_text_file(file).await?;
    let EditFile { edits } = parse_body(text.as_bytes())
        .map_err(PersonaError::from)
        .map_err(refused)?;
    send_edits(port, id, edits).await
}

/// The guidance `args` make, reading the file they name, if any.
async fn guidance_of(args: GuidanceArgs) -> Result<Option<NarrativeGuidance>, DevError> {
    let file = match &args.file {
        Some(path) => {
            let text = read_text_file(path).await?;
            let guidance = parse_body(text.as_bytes())
                .map_err(PersonaError::from)
                .map_err(refused)?;
            Some(guidance)
        }
        None => None,
    };
    Ok(args.merge(file))
}

async fn generate(
    port: u16,
    target: GenerateTarget,
    overwrite: bool,
    unplaced: bool,
    hint: Option<String>,
    asking: Asking,
) -> Result<String, DevError> {
    let model = asking.model;
    let guidance = guidance_of(asking.guidance).await?;
    match target {
        GenerateTarget::Character(character) => {
            let request = GenerateRequest {
                character: character.to_string(),
                hint,
                guidance,
                model,
                overwrite,
                unplaced,
                names_taken: Vec::new(),
                as_painted: None,
            };
            let done: Generation =
                reply_value(post_json(port, path::PERSONA_GENERATE, &request).await?)?;
            let outcome = CastOutcome::from(Ok::<_, PersonaError>(done));
            Ok(format_generation(character.as_str(), &outcome))
        }
        GenerateTarget::All => {
            let request = GenerateCastRequest {
                hint,
                guidance,
                model,
                overwrite,
            };
            let rows: Vec<CastRow> =
                reply_value(post_json(port, path::PERSONA_GENERATE_CAST, &request).await?)?;
            if rows.is_empty() {
                return Ok("no named characters in the shown scene".to_owned());
            }
            let lines: Vec<String> = rows
                .iter()
                .map(|row| format_generation(&row.character, &row.outcome))
                .collect();
            Ok(lines.join("\n"))
        }
    }
}

/// What `persona ask` takes besides the model and the guidance.
struct AskExtras {
    backfill: bool,
    backfill_sync: bool,
    coverage: bool,
    speak: bool,
    situation: Option<String>,
    recent: Vec<String>,
    asked_by: Option<String>,
    keep_back: Vec<String>,
}

async fn ask_character(
    port: u16,
    character: PersonaId,
    question: String,
    extras: AskExtras,
    asking: Asking,
) -> Result<String, DevError> {
    let request = AskRequest {
        character: character.to_string(),
        question,
        guidance: guidance_of(asking.guidance).await?,
        model: asking.model,
        backfill: extras.backfill,
        backfill_sync: extras.backfill_sync,
        coverage: extras.coverage,
        speak: extras.speak,
        situation: extras.situation,
        recent: extras.recent,
        asked_by: extras.asked_by,
        keep_back: extras.keep_back,
    };
    let started = Instant::now();
    let answered: Answered = reply_value(post_json(port, path::PERSONA_ASK, &request).await?)?;
    let sheets = super::plate::sheets_for_gains(
        port,
        &answered.spoken.character,
        &answered.spoken.said.inventory,
    )
    .await;
    Ok(format!(
        "{}\n  total: {} ms{}",
        format_answered(&answered),
        started.elapsed().as_millis(),
        sheets
            .iter()
            .map(|line| format!("\n  {line}"))
            .collect::<String>()
    ))
}

async fn cover(
    port: u16,
    character: PersonaId,
    question: String,
    asking: Asking,
) -> Result<String, DevError> {
    let request = CoverageRequest {
        character: character.to_string(),
        question,
        guidance: guidance_of(asking.guidance).await?,
        model: asking.model,
    };
    let covered: Covered = reply_value(post_json(port, path::PERSONA_COVERAGE, &request).await?)?;
    Ok(format_covered(&covered))
}

async fn backfill_character(
    port: u16,
    character: PersonaId,
    gaps: Vec<Gap>,
    asking: Asking,
) -> Result<String, DevError> {
    let request = BackfillRequest {
        character: character.to_string(),
        gaps,
        guidance: guidance_of(asking.guidance).await?,
        model: asking.model,
    };
    let done: Backfilled = reply_value(post_json(port, path::PERSONA_BACKFILL, &request).await?)?;
    Ok(format_backfilled(&character, &done))
}

async fn show_backfills(port: u16, id: PersonaId) -> Result<String, DevError> {
    let address = format!("{}?id={id}", path::PERSONA_BACKFILLS);
    let records: Vec<BackfillRecord> = reply_value(get_json(port, &address).await?)?;
    Ok(format_backfills(&id, &records))
}

async fn say(port: u16, request: SayRequest) -> Result<String, DevError> {
    let spoken: Spoken = reply_value(post_json(port, path::PERSONA_SAY, &request).await?)?;
    let sheets =
        super::plate::sheets_for_gains(port, &spoken.character, &spoken.said.inventory).await;
    Ok(format!(
        "{}{}",
        format_spoken(&spoken),
        sheets
            .iter()
            .map(|line| format!("\n  {line}"))
            .collect::<String>()
    ))
}

async fn narrate(port: u16, line: NarrateLine) -> Result<String, DevError> {
    let narrated: Narrated = reply_value(post_json(port, path::PERSONA_NARRATE, &line).await?)?;
    let mut lines = vec![format!(
        "ok (revision {}) the dungeon master says: {}",
        narrated.revision,
        line.text.trim()
    )];
    lines.extend(narrated.voice.as_ref().map(format_voiced));
    Ok(lines.join("\n"))
}

async fn generate_voice(
    port: u16,
    id: PersonaId,
    model: Option<String>,
) -> Result<String, DevError> {
    let request = VoiceRequest {
        id: id.to_string(),
        model,
    };
    let edited: Edited = reply_value(post_json(port, path::PERSONA_VOICE, &request).await?)?;
    Ok(format_voice_generated(&edited.persona))
}

async fn generate_temperament(
    port: u16,
    id: PersonaId,
    model: Option<String>,
) -> Result<String, DevError> {
    let request = TemperamentRequest {
        id: id.to_string(),
        model,
    };
    let edited: Edited =
        emotion_value(post_json(port, emotion_path::TEMPERAMENT, &request).await?)?;
    Ok(format!(
        "ok temperament written for {}",
        edited.persona.id()
    ))
}

async fn show_state(port: u16, id: PersonaId) -> Result<String, DevError> {
    let address = format!("{}?id={id}", emotion_path::STATE);
    let view: StateView = emotion_value(get_json(port, &address).await?)?;
    Ok(format_state(&view))
}

async fn reset_state(port: u16, id: PersonaId) -> Result<String, DevError> {
    let request = StateTarget { id: id.to_string() };
    let view: StateView =
        emotion_value(post_json(port, emotion_path::STATE_RESET, &request).await?)?;
    Ok(format_state(&view))
}

async fn set_state(
    port: u16,
    id: PersonaId,
    emotion: String,
    level: u8,
) -> Result<String, DevError> {
    let request = SetEmotionRequest {
        id: id.to_string(),
        emotion,
        level,
    };
    let view: StateView = emotion_value(post_json(port, emotion_path::STATE_SET, &request).await?)?;
    Ok(format_state(&view))
}

async fn set_rapport_state(
    port: u16,
    id: PersonaId,
    toward: String,
    rapport: i8,
) -> Result<String, DevError> {
    let request = SetRapportRequest {
        id: id.to_string(),
        toward,
        rapport,
    };
    let view: StateView =
        emotion_value(post_json(port, emotion_path::STATE_RAPPORT, &request).await?)?;
    Ok(format_state(&view))
}

async fn show(port: u16, id: PersonaId, audience: Audience) -> Result<String, DevError> {
    let address = show_path(&id, audience);
    Ok(match audience {
        Audience::Public => {
            let shown: PublicPersona = reply_value(get_json(port, &address).await?)?;
            format_public(&shown)
        }
        Audience::Owner => {
            let shown: Persona = reply_value(get_json(port, &address).await?)?;
            format_owner(&shown)
        }
    })
}

async fn remove(port: u16, id: PersonaId) -> Result<String, DevError> {
    let request = RemoveRequest { id: id.to_string() };
    let removed: PersonaRemoved =
        reply_value(post_json(port, path::PERSONA_REMOVE, &request).await?)?;
    Ok(format!("ok removed {}", removed.id))
}

/// Runs one persona command against the host on `port`.
pub async fn run(port: u16, command: PersonaCommand) -> Result<String, DevError> {
    match command {
        PersonaCommand::List => {
            let list: Vec<PersonaSummary> = reply_value(get_json(port, path::PERSONA).await?)?;
            Ok(format_list(&list))
        }
        PersonaCommand::Show { id, audience } => show(port, id, audience).await,
        PersonaCommand::Write { id, path: file } => write_file(port, &id, &file).await,
        PersonaCommand::Edit { id, edits } => send_edits(port, &id, edits).await,
        PersonaCommand::EditFile { id, path: file } => edit_file(port, &id, &file).await,
        PersonaCommand::Remove { id } => remove(port, id).await,
        PersonaCommand::Generate {
            target,
            overwrite,
            unplaced,
            hint,
            asking,
        } => generate(port, target, overwrite, unplaced, hint, asking).await,
        PersonaCommand::Ask {
            character,
            question,
            backfill,
            backfill_sync,
            coverage,
            speak,
            situation,
            recent,
            asked_by,
            keep_back,
            asking,
        } => {
            let extras = AskExtras {
                backfill,
                backfill_sync,
                coverage,
                speak,
                situation,
                recent,
                asked_by,
                keep_back,
            };
            ask_character(port, character, question, extras, asking).await
        }
        PersonaCommand::Coverage {
            character,
            question,
            asking,
        } => cover(port, character, question, asking).await,
        PersonaCommand::Backfill {
            character,
            gaps,
            asking,
        } => backfill_character(port, character, gaps, asking).await,
        PersonaCommand::Backfills { id } => show_backfills(port, id).await,
        PersonaCommand::Converse(request) => converse(port, request).await,
        PersonaCommand::Frame {
            picture,
            lines,
            gate_percent,
            model,
            count,
        } => judge_frame(port, picture, lines, (gate_percent, model), count).await,
        PersonaCommand::Watch(options) => watch_lines(port, options).await,
        PersonaCommand::ShowPicture {
            picture,
            room,
            caption,
            hold,
        } => {
            show_picture(
                port,
                &picture,
                &room,
                caption.as_deref(),
                Duration::from_secs(hold),
            )
            .await
        }
        PersonaCommand::StoryPlot {
            premise,
            cast,
            scenes,
            model,
        } => {
            let request = super::story::StoryRequest {
                premise,
                cast,
                scenes,
                seated: false,
                two_pass: false,
                model,
            };
            super::story::plot_story(port, request).await
        }
        PersonaCommand::StoryShow => super::story::show_story(port).await,
        PersonaCommand::StoryReset => super::story::reset_story(port).await,
        PersonaCommand::StoryBeats { scene } => super::story::scene_beats(port, scene).await,
        PersonaCommand::StoryNext {
            place,
            recent,
            opening,
            after,
            unplayed,
            arrived,
            model,
        } => {
            let request = super::story_next::NextRequest {
                place,
                present: Vec::new(),
                recent,
                arrived,
                opening,
                after,
                unplayed,
                model,
            };
            super::story_next::next_story_move(port, request).await
        }
        PersonaCommand::StoryAuthor { file, players } => {
            let text = crate::dev::read_text_file(&file).await?;
            let story = serde_json::from_str(&text).map_err(|error| DevError::UnreadableFile {
                path: file.clone(),
                message: error.to_string(),
            })?;
            let request = super::story::AuthorRequest { story, players };
            super::story::author_story(port, request).await
        }
        PersonaCommand::FrameEvery(change) => {
            let state = match change {
                None => {
                    let reply: super::frame::FrameEveryReply =
                        get_json(port, super::frame::PERSONA_FRAME_EVERY).await?;
                    crate::dev_client::reply_value(reply)?
                }
                Some(every_seconds) => {
                    let reply: super::frame::FrameEveryReply = post_json(
                        port,
                        super::frame::PERSONA_FRAME_EVERY,
                        &super::frame::FrameEveryRequest { every_seconds },
                    )
                    .await?;
                    crate::dev_client::reply_value(reply)?
                }
            };
            Ok(format!(
                "scene-update timer: running={} effective={}s override={} default={}s",
                state.running,
                state.effective_every_ms / 1_000,
                state
                    .override_every_ms
                    .map_or_else(|| "default".to_owned(), |ms| format!("{}s", ms / 1_000)),
                state.default_every_seconds
            ))
        }
        PersonaCommand::QuestPick(request) => super::story_quest::quest_pick(port, request).await,
        PersonaCommand::Riddle { request, judging } => {
            super::story_quest::riddle_line(port, request, judging).await
        }
        PersonaCommand::StoryClues {
            place,
            line,
            spell,
            look,
            thing,
            model,
        } => {
            let request = super::story_clues::CluesRequest {
                place,
                line,
                spell,
                look,
                thing,
                model,
            };
            super::story_clues::line_clues(port, request).await
        }
        PersonaCommand::StoryItem {
            place,
            subject,
            model,
        } => {
            let request = super::story_items::ItemRequest {
                place,
                subject,
                model,
            };
            super::story_items::item_sheet(port, request).await
        }
        PersonaCommand::StoryItemPicture { item, picture } => {
            let request = super::story_items::ItemPicture { item, picture };
            super::story_items::item_picture(port, request).await
        }
        PersonaCommand::StoryWays { model } => {
            super::story_way::story_ways(port, super::story_way::WaysRequest { model }).await
        }
        PersonaCommand::StoryPresent { model } => {
            let request = super::story_present::PresentRequest { model };
            super::story_present::story_present(port, request).await
        }
        PersonaCommand::StoryStandIn {
            place,
            cause,
            present,
        } => {
            let request = super::story_present::StandInRequest {
                place,
                cause,
                present,
            };
            super::story_present::story_stand_in(port, request).await
        }
        PersonaCommand::StoryCompany => super::story_present::story_company(port).await,
        PersonaCommand::StoryEnding { place, epilogue } => {
            let request = super::story_mark::EndingRequest { place, epilogue };
            super::story_mark::story_ending(port, request).await
        }
        PersonaCommand::StoryWayPlates { party, looks } => {
            super::story_way::way_plates(port, &party, &looks).await
        }
        PersonaCommand::StoryPhase {
            recent,
            arrived,
            set_off,
            model,
        } => {
            let request = super::story_way::PhaseRequest {
                present: Vec::new(),
                recent,
                arrived,
                set_off,
                model,
            };
            super::story_way::story_phase(port, request).await
        }
        PersonaCommand::StoryNarrate {
            place,
            moment,
            recent,
            clues,
            told,
            model,
        } => {
            let request = NarrateRequest {
                place,
                moment,
                recent,
                clues,
                told,
                model,
            };
            story_narration(port, request).await
        }
        PersonaCommand::Narrate { text, speak } => narrate(port, NarrateLine { text, speak }).await,
        PersonaCommand::StoryMoves { scene, model } => {
            super::story::plot_scene_moves(port, scene, model).await
        }
        PersonaCommand::Addressed {
            speaker,
            line,
            recent,
            intent,
            reply,
            model,
        } => {
            let request = super::address::AddressRequest {
                line,
                speaker: speaker.to_string(),
                speakers: Vec::new(),
                recent,
                intent,
                reply,
                model,
            };
            super::converse::who_is_addressed(port, request).await
        }
        PersonaCommand::Perceive(command) => super::perceive::cli::run(port, command).await,
        PersonaCommand::Declare(command) => super::declare::run(port, command).await,
        PersonaCommand::Check(command) => super::check::cli::run(port, command).await,
        PersonaCommand::Intent(command) => super::intent::run(port, command).await,
        PersonaCommand::StoryApply { model } => super::story::apply_story(port, model).await,
        PersonaCommand::Say {
            character,
            situation,
            model,
            speak,
            recent,
            asked_by,
            intent,
            strike,
            text,
            expect,
            keep_back,
        } => {
            let request = SayRequest {
                character: character.to_string(),
                situation,
                model,
                speak,
                recent,
                asked_by,
                intent,
                strike,
                text,
                expect,
                keep_back,
            };
            say(port, request).await
        }
        PersonaCommand::VoiceGenerate { id, model } => generate_voice(port, id, model).await,
        PersonaCommand::TemperamentGenerate { id, model } => {
            generate_temperament(port, id, model).await
        }
        PersonaCommand::State { id } => show_state(port, id).await,
        PersonaCommand::StateReset { id } => reset_state(port, id).await,
        PersonaCommand::StateSet { id, emotion, level } => {
            set_state(port, id, emotion, level).await
        }
        PersonaCommand::StateRapport {
            id,
            toward,
            rapport,
        } => set_rapport_state(port, id, toward, rapport).await,
        PersonaCommand::StateKnows { id, toward, known } => {
            let request = SetKnownRequest {
                id: id.to_string(),
                toward,
                known,
            };
            let view: StateView =
                emotion_value(post_json(port, emotion_path::STATE_KNOWS, &request).await?)?;
            Ok(format_state(&view))
        }
    }
}
