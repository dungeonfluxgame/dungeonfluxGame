//! Execution dispatcher for `PersonaCommand` against a running dev host.

use std::time::Duration;

use super::client::{
    AskExtras, ask_character, backfill_character, cover, edit_file, generate, generate_temperament,
    generate_voice, narrate, remove, reply_value, reset_state, say, send_edits, set_knows_state,
    set_rapport_state, set_state, show, show_backfills, show_state, write_file,
};
use super::command::PersonaCommand;
use crate::dev::DevError;
use crate::dev_client::{get_json, post_json};
use crate::persona::address::AddressRequest;
use crate::persona::converse::{converse, who_is_addressed};
use crate::persona::format::format_list;
use crate::persona::frame::{FrameEveryReply, FrameEveryRequest, PERSONA_FRAME_EVERY};
use crate::persona::frame_watch::{judge_frame, show_picture, watch_lines};
use crate::persona::request::{PersonaSummary, SayRequest};
use crate::persona::routes::{NarrateLine, path};
use crate::persona::story::{
    AuthorRequest, StoryRequest, apply_story, author_story, plot_scene_moves, plot_story,
    reset_story, scene_beats, show_story,
};
use crate::persona::story_clues::{CluesRequest, line_clues};
use crate::persona::story_items::{ItemPicture, ItemRequest, item_picture, item_sheet};
use crate::persona::story_mark::{EndingRequest, story_ending};
use crate::persona::story_narrate::{NarrateRequest, story_narration};
use crate::persona::story_next::{NextRequest, next_story_move};
use crate::persona::story_present::{
    PresentRequest, StandInRequest, story_company, story_present, story_stand_in,
};
use crate::persona::story_quest::{quest_pick, riddle_line};
use crate::persona::story_way::{PhaseRequest, WaysRequest, story_phase, story_ways, way_plates};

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
            let request = StoryRequest {
                premise,
                cast,
                scenes,
                seated: false,
                two_pass: false,
                model,
            };
            plot_story(port, request).await
        }
        PersonaCommand::StoryShow => show_story(port).await,
        PersonaCommand::StoryReset => reset_story(port).await,
        PersonaCommand::StoryBeats { scene } => scene_beats(port, scene).await,
        PersonaCommand::StoryNext {
            place,
            recent,
            opening,
            after,
            unplayed,
            arrived,
            model,
        } => {
            let request = NextRequest {
                place,
                present: Vec::new(),
                recent,
                arrived,
                opening,
                after,
                unplayed,
                model,
            };
            next_story_move(port, request).await
        }
        PersonaCommand::StoryAuthor { file, players } => {
            let text = crate::dev::read_text_file(&file).await?;
            let story = serde_json::from_str(&text).map_err(|error| DevError::UnreadableFile {
                path: file.clone(),
                message: error.to_string(),
            })?;
            let request = AuthorRequest { story, players };
            author_story(port, request).await
        }
        PersonaCommand::FrameEvery(change) => {
            let state = match change {
                None => {
                    let reply: FrameEveryReply = get_json(port, PERSONA_FRAME_EVERY).await?;
                    crate::dev_client::reply_value(reply)?
                }
                Some(every_seconds) => {
                    let reply: FrameEveryReply = post_json(
                        port,
                        PERSONA_FRAME_EVERY,
                        &FrameEveryRequest { every_seconds },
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
        PersonaCommand::QuestPick(request) => quest_pick(port, request).await,
        PersonaCommand::Riddle { request, judging } => riddle_line(port, request, judging).await,
        PersonaCommand::StoryClues {
            place,
            line,
            spell,
            look,
            thing,
            model,
        } => {
            let request = CluesRequest {
                place,
                line,
                spell,
                look,
                thing,
                model,
            };
            line_clues(port, request).await
        }
        PersonaCommand::StoryItem {
            place,
            subject,
            model,
        } => {
            let request = ItemRequest {
                place,
                subject,
                model,
            };
            item_sheet(port, request).await
        }
        PersonaCommand::StoryItemPicture { item, picture } => {
            let request = ItemPicture { item, picture };
            item_picture(port, request).await
        }
        PersonaCommand::StoryWays { model } => story_ways(port, WaysRequest { model }).await,
        PersonaCommand::StoryPresent { model } => {
            let request = PresentRequest { model };
            story_present(port, request).await
        }
        PersonaCommand::StoryStandIn {
            place,
            cause,
            present,
        } => {
            let request = StandInRequest {
                place,
                cause,
                present,
            };
            story_stand_in(port, request).await
        }
        PersonaCommand::StoryCompany => story_company(port).await,
        PersonaCommand::StoryEnding { place, epilogue } => {
            let request = EndingRequest { place, epilogue };
            story_ending(port, request).await
        }
        PersonaCommand::StoryWayPlates { party, looks } => way_plates(port, &party, &looks).await,
        PersonaCommand::StoryPhase {
            recent,
            arrived,
            set_off,
            model,
        } => {
            let request = PhaseRequest {
                present: Vec::new(),
                recent,
                arrived,
                set_off,
                model,
            };
            story_phase(port, request).await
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
        PersonaCommand::StoryMoves { scene, model } => plot_scene_moves(port, scene, model).await,
        PersonaCommand::Addressed {
            speaker,
            line,
            recent,
            intent,
            reply,
            model,
        } => {
            let request = AddressRequest {
                line,
                speaker: speaker.to_string(),
                speakers: Vec::new(),
                recent,
                intent,
                reply,
                model,
            };
            who_is_addressed(port, request).await
        }
        PersonaCommand::Perceive(command) => {
            crate::persona::perceive::cli::run(port, command).await
        }
        PersonaCommand::Declare(command) => crate::persona::declare::run(port, command).await,
        PersonaCommand::Check(command) => crate::persona::check::cli::run(port, command).await,
        PersonaCommand::Intent(command) => crate::persona::intent::run(port, command).await,
        PersonaCommand::StoryApply { model } => apply_story(port, model).await,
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
            set_knows_state(port, id, toward, known).await
        }
    }
}
