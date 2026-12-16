//! Usage strings and field lists for the `persona` dev CLI verbs.

use df_content::persona::PersonaField;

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
