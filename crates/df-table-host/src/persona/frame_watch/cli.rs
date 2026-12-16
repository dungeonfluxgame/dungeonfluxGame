//! Top-level dev CLI commands for `persona watch`, `persona show-picture`, and `persona frame`.

use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::time::MissedTickBehavior;

use df_types::saturating_millis;

use crate::cast::request::CastList;
use crate::cast::routes::path as cast_path;
use crate::command::bad_choice;
use crate::dev::DevError;
use crate::dev_client::{get_json, reply_value};
use crate::persona::converse::speakers_of;
use crate::persona::declare::WatchDeclared;
use crate::persona::frame::{FrameAsk, FrameMoment, FrameRequest, PieceCount, RevealedTiming};
use crate::persona::plate::{
    Reveal, SharedScreen, make_reveal, put_caption_back, queue_reveal, show_with_cast,
};

use super::client::{ask_judge, mark_revealed, reveal_refusal, set_reference_cap, shown_name};
use super::options::{DEFAULT_REVEAL_HOLD_SECONDS, FrameOptions, WATCH_TICK, WatchInput};
use super::state::FrameWatch;

/// `persona watch`: frames for a talk spoken elsewhere, one `persona say` or `persona ask` per
/// line (as `development/market-thread.sh` does). Each line of standard input is
/// `<speaker id> | <line>`, judged and framed as in `persona converse frames=`, or
/// `@focus <text>`, an insert of a found clue captioned with `<text>`. Beside the input a tick
/// (owned here, so it stops with the watch) reports the frames that finished, gives the screen back
/// after an insert's hold and starts the scheduled frames. At the end of input the frames still
/// being made are waited for, and the transcript is given.
pub(in crate::persona) async fn watch_lines(
    port: u16,
    options: FrameOptions,
) -> Result<String, DevError> {
    let listed: crate::cast::request::CastReply<CastList> = get_json(port, cast_path::CAST).await?;
    let cast = reply_value(listed)?;
    let picture = cast.picture.clone();
    let mut speakers = speakers_of(cast);
    let mut transcript = Vec::new();
    // TODO(DEV-12): a watch over a scene with someone of the stored story who has a look: the
    // insert's prompt and the identify request describe them by it.
    // Someone of the stored story is drawn and found by the look its author gave them, ahead of
    // their job, so they look the same in every picture; a seat's hero keeps theirs here (their
    // locked design is taken where a frame draws them).
    let others: Vec<String> = speakers
        .iter()
        .filter(|speaker| crate::seat::scenario::hero_of_persona(&speaker.id).is_none())
        .map(|speaker| speaker.id.clone())
        .collect();
    match crate::persona::hero_look::hero_looks_from(port, others).await {
        Ok(looks) => {
            for speaker in &mut speakers {
                if let Some(look) = looks.get(&speaker.id) {
                    speaker.job = look.clone();
                }
            }
        }
        Err(error) => transcript.push(format!(
            "  the authored looks are not read, so everyone is drawn by their job: {error}"
        )),
    }
    let refs_max = options.refs_max;
    let mut watch = FrameWatch::new(options, &speakers, &picture);
    if let Some(maximum) = refs_max {
        match set_reference_cap(port, maximum).await {
            Ok(()) => transcript.push(format!("  at most {maximum} pictures to a plate request")),
            Err(error) => transcript.push(format!("  reference cap not set: {error}")),
        }
    }
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    let mut tick = tokio::time::interval(WATCH_TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut turn = 0;
    loop {
        // Reading a line is cancel safe: a tick that wins loses no input.
        let entry = tokio::select! {
            entry = input.next_line() => entry.map_err(|error| DevError::UnreadableFile {
                path: "<stdin>".into(),
                message: error.to_string(),
            })?,
            _ = tick.tick() => {
                watch.on_tick(port, turn, &mut transcript).await;
                continue;
            }
        };
        let Some(entry) = entry else {
            break;
        };
        match WatchInput::parse(&entry) {
            WatchInput::Unreadable => transcript.push(format!(
                "  not '<speaker id> | <line>', '@focus <text>', '@show <picture> | <caption> | \
                 <seconds>' or '@declare <speaker id> | <json>', skipped: {entry}"
            )),
            WatchInput::Show {
                picture,
                caption,
                hold,
            } => {
                let hold = Duration::from_secs(hold.unwrap_or(DEFAULT_REVEAL_HOLD_SECONDS));
                transcript.push(format!("  show: {picture}"));
                watch
                    .reveal(port, turn, (picture, caption, hold), &mut transcript)
                    .await;
            }
            WatchInput::Declare { speaker: id, body } => {
                let declared = serde_json::from_str::<WatchDeclared>(body);
                let Some(speaker) = speakers.iter().find(|speaker| speaker.id == id) else {
                    transcript.push(format!("  {id} is not in the scene, skipped"));
                    continue;
                };
                match declared {
                    Ok(declared) => {
                        turn += 1;
                        transcript.push(format!(
                            "[{turn:02}] {} (declaring): {}",
                            speaker.display_name, declared.line
                        ));
                        watch
                            .declare(port, turn, (speaker, declared), &mut transcript)
                            .await;
                    }
                    Err(error) => {
                        transcript.push(format!("  not a declaration from {id}, skipped: {error}"))
                    }
                }
            }
            WatchInput::Focus { item, text } => {
                transcript.push(format!("  focus: {text}"));
                watch.focus(port, turn, (item, text), &mut transcript).await;
            }
            WatchInput::Line {
                speaker: id,
                line,
                chosen,
            } => {
                let Some(speaker) = speakers.iter().find(|speaker| speaker.id == id) else {
                    transcript.push(format!("  {id} is not in the scene, skipped"));
                    continue;
                };
                turn += 1;
                transcript.push(format!("[{turn:02}] {}: {line}", speaker.display_name));
                if let Some(request) = watch
                    .line_request(port, speaker, (line, chosen), &mut transcript)
                    .await
                {
                    watch.ask_later(port, turn, request, None);
                }
            }
        }
    }
    watch.leave(port, &mut transcript).await;
    Ok(transcript.join("\n"))
}

/// `persona show-picture`: shows `picture`, one the library already holds, for `hold` as `@show`
/// does in a watch (an insert with `room`'s layout, `caption` on the caption bar, nothing made),
/// then puts `room` and the caption that was there back. For a call without a watch: it waits out
/// the hold. An unknown picture is refused and logged.
pub(in crate::persona) async fn show_picture(
    port: u16,
    picture: &str,
    room: &str,
    caption: Option<&str>,
    hold: Duration,
) -> Result<String, DevError> {
    // The frame's name is a plain file name whatever the picture's is.
    let stem: String = picture
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect();
    let name = format!("show-{stem}");
    let revealed = |refused| RevealedTiming {
        picture: picture.to_owned(),
        hold_ms: saturating_millis(hold),
        refused,
        behind: 0,
    };
    if let Some(refusal) = reveal_refusal(port, picture).await? {
        mark_revealed(
            port,
            &name,
            (FrameMoment::Failed, Duration::ZERO),
            revealed(Some(refusal)),
        )
        .await?;
        return Err(DevError::Command(bad_choice(
            "picture",
            picture,
            format!("a picture of the media library ({})", refusal.key()),
        )));
    }
    mark_revealed(
        port,
        &name,
        (FrameMoment::Started, Duration::ZERO),
        revealed(None),
    )
    .await?;
    let started = Instant::now();
    let reveal = Reveal {
        name: &name,
        picture,
        room,
        caption,
        hold,
    };
    let screen = SharedScreen::default();
    let ticket = queue_reveal(&screen);
    let (summary, captioned) = make_reveal(port, &screen, reveal, ticket)
        .await
        .map_err(|(_, error)| *error)?;
    mark_revealed(
        port,
        &name,
        (FrameMoment::Shown, started.elapsed()),
        revealed(None),
    )
    .await?;
    tokio::time::sleep(hold).await;
    if let Some(captioned) = captioned {
        put_caption_back(port, captioned.before).await?;
    }
    show_with_cast(port, room, room)
        .await
        .map_err(|(_, error)| *error)?;
    mark_revealed(
        port,
        &name,
        (FrameMoment::Ended, started.elapsed()),
        revealed(None),
    )
    .await?;
    Ok(format!(
        "{summary}; the room is back after {} s",
        hold.as_secs()
    ))
}

/// `persona frame`: judges `lines` against the picture `picture` describes, for the characters
/// of the shown scene, and says what changed and whether it passes the gate.
pub(in crate::persona) async fn judge_frame(
    port: u16,
    picture: String,
    lines: Vec<String>,
    (gate_percent, model): (Option<u8>, Option<String>),
    count: Option<PieceCount>,
) -> Result<String, DevError> {
    let listed: crate::cast::request::CastReply<CastList> = get_json(port, cast_path::CAST).await?;
    let cast = reply_value(listed)?;
    let speakers = speakers_of(cast);
    let request = FrameRequest {
        picture,
        lines,
        speakers: speakers.clone(),
        gate_percent,
        model,
        last_shot: None,
        peak_percent: 0,
        last_inspected: None,
        chosen_item: None,
        count,
        ask: FrameAsk::Line {},
        picture_target_characters: None,
    };
    let judged = ask_judge(port, &request).await?;
    let mut text = vec![format!(
        "{}% changed (gate {}): {}",
        judged.changed_percent,
        judged.gate_percent,
        if judged.triggered {
            "a new frame"
        } else {
            "the picture stays"
        }
    )];
    for change in &judged.changes {
        text.push(format!(
            "  {} {}: {}",
            shown_name(&speakers, change.character.as_deref()),
            change.kind,
            change.now
        ));
    }
    if let Some(offered) = &judged.inspecting {
        text.push(format!("  inspecting: {} ({})", offered.name, offered.id));
    }
    text.push(format!("  shot: {} ({})", judged.shot, judged.shot_look));
    text.push(format!("  next picture: {}", judged.next_picture));
    if let Some(pieces) = judged.pieces_shown {
        text.push(format!("pieces_shown={pieces}"));
    }
    Ok(text.join("\n"))
}
