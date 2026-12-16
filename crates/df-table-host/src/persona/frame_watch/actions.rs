//! Immediate watch actions that bypass the frame judge gate: declared physical actions
//! (`@declare`) and library-picture reveals (`@show`).

use std::time::{Duration, Instant};

use df_types::saturating_millis;

use crate::movement::brief::BriefStyle;
use crate::persona::converse::Speaker;
use crate::persona::declare::{NO_DUPLICATES, WatchDeclared, declared_scene, held_by, plan_base};
use crate::persona::frame::{
    DeclaredRejected, DeclaredTiming, DroppedWhy, FrameAsk, FrameMoment, FrameReason, FrameRequest,
    RevealedTiming,
};
use crate::persona::plate::{
    Attempt, Painting, Reveal, RoomTurn, Shown, begin_declaration, figures_in, make_declared,
    make_reveal, queue_reveal,
};
use crate::world::InventoryItem;

use super::client::{
    append_inventory_sheets, ask_judge, mark, mark_dropped, mark_revealed, reveal_refusal,
};
use super::options::room_prompt;
use super::state::{FrameWatch, InFlight, Made};

impl FrameWatch {
    /// A character declares the action they are doing right now (`@declare`, after line `turn`):
    /// an emergency plate of the scene showing it. No judge is asked and no slot is waited for, and
    /// no cap on the plates being made holds it back (the most frames made still does: that cap is
    /// the spend). An emergency plate still on its way is replaced by this one, every room plate
    /// started before it is superseded (`begin_declaration`), and the plate is made after the
    /// speaker's reference sheet first and the sheets of what their hands use next, within the
    /// image backend's room for pictures, as an edit of the picture on screen (painted anew when
    /// there is none). The picture's words are the speaker's look and the action, never a name.
    pub(in crate::persona) async fn declare(
        &mut self,
        port: u16,
        turn: u32,
        (speaker, declared): (&Speaker, WatchDeclared),
        transcript: &mut Vec<String>,
    ) {
        self.housekeep(port, transcript).await;
        if self.made >= self.options.maximum_frames {
            transcript.push(format!(
                "  declaration after line {turn} not drawn: the most frames ({}) are made",
                self.made
            ));
            return;
        }
        let held = match held_by(port, &speaker.id).await {
            Ok(held) => held,
            Err(error) => {
                transcript.push(format!(
                    "  the inventory of {} is not read, so nothing they hold is drawn: {error}",
                    speaker.id
                ));
                Vec::new()
            }
        };
        let in_use: Vec<(String, InventoryItem)> = declared
            .action
            .items_in_use
            .iter()
            .filter_map(|wanted| {
                held.iter()
                    .find(|item| item.id == *wanted && item.count > 0)
                    .map(|item| (speaker.id.clone(), item.clone()))
            })
            .collect();
        let names: Vec<String> = in_use.iter().map(|(_, item)| item.name.clone()).collect();
        // A seated hero is drawn by their look studio's design, anyone else by their job.
        let look = match crate::persona::hero_look::hero_looks_from(port, vec![speaker.id.clone()])
            .await
        {
            Ok(mut looks) => looks.remove(&speaker.id),
            Err(error) => {
                transcript.push(format!(
                    "  the look of {} is not read, so they are drawn by their job: {error}",
                    speaker.id
                ));
                None
            }
        };
        let scene = declared_scene(
            look.as_deref().unwrap_or(&speaker.job),
            &declared.action,
            &names,
            self.characters.len(),
        );
        let request = FrameRequest {
            picture: self.picture.clone(),
            lines: Vec::new(),
            speakers: self.speakers.clone(),
            gate_percent: self.options.gate_percent,
            model: None,
            last_shot: self.last_shot.clone(),
            peak_percent: 0,
            last_inspected: None,
            chosen_item: None,
            count: None,
            ask: FrameAsk::Declare {
                scene: scene.clone(),
            },
            picture_target_characters: None,
        };
        let judgement = match ask_judge(port, &request).await {
            Ok(judgement) => judgement,
            Err(error) => {
                transcript.push(format!(
                    "  declaration after line {turn} not drawn, the frame settings are not read: \
                     {error}"
                ));
                return;
            }
        };
        self.sync_screen_settings(judgement.show.clone());
        // One emergency plate at a time: a newer declaration replaces an older one on its way.
        for older in self
            .in_flight
            .iter()
            .filter(|frame| frame.reason == FrameReason::Declared)
        {
            older.task.abort();
            transcript.push(format!(
                "  declared plate {} replaced by a newer declaration",
                older.name
            ));
            let why = DroppedWhy::Replaced;
            if let Err(error) = mark_dropped(
                port,
                &older.name,
                older.reason,
                older.started.elapsed(),
                why,
            )
            .await
            {
                transcript.push(format!("  end of {} not recorded: {error}", older.name));
            }
        }
        self.in_flight
            .retain(|frame| frame.reason != FrameReason::Declared);
        self.made += 1;
        let number = self.made;
        let name = format!("{}-{number}", self.options.name);
        let waiting = begin_declaration(&self.screen, number, &name);
        let superseded = self.rooms_in_flight();
        // An edit keeps what the picture on screen shows: one that holds more figures than the
        // scene's cast would carry the extra ones into the action, so it is painted anew from the
        // place's words instead.
        let on_screen = (!self.newest_picture.is_empty()).then(|| self.newest_picture.clone());
        let figures = match &on_screen {
            Some(picture) => figures_in(port, picture).await,
            None => None,
        };
        let plan = plan_base(on_screen.is_some(), figures, self.characters.len());
        let base = on_screen.filter(|_| plan.edit);
        let fresh_words = {
            let place = self.options.scene.as_deref().unwrap_or(&self.picture);
            format!("{place} {}", judgement.next_picture)
        };
        let scene_words = if plan.edit {
            judgement.next_picture.clone()
        } else {
            fresh_words.clone()
        };
        let style = BriefStyle::default();
        let prompt = room_prompt(
            &style,
            base.as_ref().map(|_| judgement.edit_rule.as_str()),
            &judgement.shot_look,
            &scene_words,
        );
        // A picture that shows more people than the cast is made once more, painted anew.
        let fresh_prompt = room_prompt(&style, None, &judgement.shot_look, &fresh_words);
        // The speaker's sheet comes first, so the backend's room for pictures never loses it.
        let mut characters = self.characters.clone();
        if let Some(at) = characters
            .iter()
            .position(|character| character.name == speaker.id)
        {
            let own = characters.remove(at);
            characters.insert(0, own);
        }
        let mut sheets = Vec::new();
        append_inventory_sheets(
            port,
            characters.len(),
            base.is_some(),
            in_use,
            &mut sheets,
            transcript,
        )
        .await;
        transcript.push(format!(
            "  frame {number} ({name}) started for a declaration after line {turn}, declared, \
             superseding {superseded} room plate(s) ({waiting} waiting), {}",
            base.as_deref().map_or_else(
                || "painted anew".to_owned(),
                |base| format!("editing {base}")
            )
        ));
        transcript.push(format!(
            "  declared plate base={} reason={} ({} figure(s) in the picture on screen, {} in the \
             cast)",
            plan.way(),
            plan.reason,
            figures.map_or_else(|| "unread".to_owned(), |found| found.to_string()),
            self.characters.len()
        ));
        self.ensure_spinner(port, transcript).await;
        let since_start = self.last_start.unwrap_or(self.began).elapsed();
        if let Err(error) = mark(
            port,
            &name,
            (FrameMoment::Started, FrameReason::Declared),
            since_start,
            None,
        )
        .await
        {
            transcript.push(format!("  frame {number} start not recorded: {error}"));
        }
        let hold = self.declare_hold();
        let screen = self.screen.clone();
        let cast_from = Some(self.cast_picture.clone());
        let mut avoid = style.avoid;
        avoid.extend(NO_DUPLICATES.map(str::to_owned));
        let task_name = name.clone();
        let who = speaker.id.clone();
        let reason = FrameReason::Declared;
        let superseded_count = u32::try_from(superseded).unwrap_or(u32::MAX);
        let started = Instant::now();
        let cast = u32::try_from(characters.len()).unwrap_or(u32::MAX);
        let task = tokio::spawn(async move {
            let attempts = [
                Attempt {
                    name: task_name.clone(),
                    painting: Painting {
                        prompt: &prompt,
                        avoid: &avoid,
                        sheets: &sheets,
                    },
                    base: base.as_deref(),
                },
                Attempt {
                    name: format!("{task_name}-redo"),
                    painting: Painting {
                        prompt: &fresh_prompt,
                        avoid: &avoid,
                        sheets: &sheets,
                    },
                    base: None,
                },
            ];
            let made = make_declared(
                port,
                attempts,
                characters,
                RoomTurn {
                    number,
                    screen,
                    cast_from,
                    cued: false,
                    emergency: Some(hold),
                },
            )
            .await;
            let finished = Instant::now();
            let (made, picture, timing) = match made {
                Ok(done) => {
                    let took = finished - started;
                    let total: Duration = done.makings.iter().sum();
                    let note = DeclaredTiming {
                        who,
                        superseded: superseded_count,
                        queue_wait_ms: saturating_millis(took.saturating_sub(total)),
                        made_ms: saturating_millis(done.makings.last().copied().unwrap_or(took)),
                        base: plan.way().to_owned(),
                        reason: plan.reason.to_owned(),
                        attempt: done.attempt,
                        first_made_ms: done
                            .makings
                            .first()
                            .filter(|_| done.makings.len() > 1)
                            .map(|first| saturating_millis(*first)),
                        rejected: done.rejected.map(|people| DeclaredRejected {
                            people: u32::try_from(people).unwrap_or(u32::MAX),
                            cast,
                        }),
                    };
                    // A refused plate is a failed one: the room stays as it is.
                    let moment = if done.shown.on_screen {
                        Some(FrameMoment::Shown)
                    } else if done.rejected.is_some() {
                        Some(FrameMoment::Failed)
                    } else {
                        None
                    };
                    let timing = match moment {
                        Some(moment) => {
                            mark(port, &task_name, (moment, reason), took, Some(note)).await
                        }
                        None => match done.shown.dropped {
                            Some(why) => mark_dropped(port, &task_name, reason, took, why).await,
                            None => Ok(()),
                        },
                    };
                    (Ok(done.shown), done.picture, timing)
                }
                Err(failure) => (Err(failure), None, Ok(())),
            };
            Made {
                made,
                finished,
                timing,
                picture,
            }
        });
        // The newest picture shows the declared action; the talk before it is behind it.
        self.picture = scene_words;
        self.clear_since_lines();
        self.last_cued = Some(started);
        self.in_flight.push_back(InFlight {
            number,
            name,
            reason,
            started,
            after_turn: turn,
            hold: None,
            task,
        });
    }

    /// Shows a picture the library already holds, as it is (`@show <picture> | <caption> |
    /// <seconds>`, after line `turn`): an insert of it with the room's layout, its caption on the
    /// caption bar, held for `hold`, then the room returns. Nothing is made and no model is asked.
    /// It is shown at once (`claim_reveal`), and is no new picture of the talk: the plates waiting
    /// for their slots are not dropped, and the picture the next edit starts from does not
    /// change. A picture the library does not hold is refused, logged with its reason, and
    /// nothing changes on screen.
    pub(in crate::persona) async fn reveal(
        &mut self,
        port: u16,
        turn: u32,
        (picture, caption, hold): (&str, &str, Duration),
        transcript: &mut Vec<String>,
    ) {
        self.housekeep(port, transcript).await;
        let revealed = |refused, behind| RevealedTiming {
            picture: picture.to_owned(),
            hold_ms: saturating_millis(hold),
            refused,
            behind,
        };
        let name = format!("{}-show-{}", self.options.name, self.reveals + 1);
        match reveal_refusal(port, picture).await {
            Ok(None) => {}
            Ok(Some(refusal)) => {
                transcript.push(format!("  {picture} is not shown: {}", refusal.key()));
                let failed = (FrameMoment::Failed, Duration::ZERO);
                if let Err(error) =
                    mark_revealed(port, &name, failed, revealed(Some(refusal), 0)).await
                {
                    transcript.push(format!("  refusal not recorded: {error}"));
                }
                return;
            }
            Err(error) => {
                transcript.push(format!(
                    "  {picture} is not shown, the library is not read: {error}"
                ));
                return;
            }
        }
        // A revealed picture waits for the ones before it to hold their whole time: a sequence.
        let ticket = queue_reveal(&self.screen);
        let behind = u32::try_from(ticket.behind).unwrap_or(u32::MAX);
        self.reveals += 1;
        let since_start = self.last_start.unwrap_or(self.began).elapsed();
        if let Err(error) = mark_revealed(
            port,
            &name,
            (FrameMoment::Started, since_start),
            revealed(None, behind),
        )
        .await
        {
            transcript.push(format!("  start of {name} not recorded: {error}"));
        }
        transcript.push(format!(
            "  {name} started: {picture} for {:.1} s, no picture made, {behind} ahead of it",
            hold.as_secs_f32()
        ));
        let screen = self.screen.clone();
        let room = self.cast_picture.clone();
        let task_name = name.clone();
        let picture = picture.to_owned();
        let caption = (!caption.is_empty()).then(|| caption.to_owned());
        let started = Instant::now();
        let task = tokio::spawn(async move {
            let made = make_reveal(
                port,
                &screen,
                Reveal {
                    name: &task_name,
                    picture: &picture,
                    room: &room,
                    caption: caption.as_deref(),
                    hold,
                },
                ticket,
            )
            .await
            .map(|(summary, captioned)| Shown {
                own_cast: false,
                on_screen: true,
                dropped: None,
                making: None,
                summary,
                captioned,
            });
            let finished = Instant::now();
            let timing = match &made {
                Ok(_) => {
                    let shown = (FrameMoment::Shown, finished - started);
                    mark_revealed(
                        port,
                        &task_name,
                        shown,
                        RevealedTiming {
                            picture,
                            hold_ms: saturating_millis(hold),
                            refused: None,
                            behind,
                        },
                    )
                    .await
                }
                Err(_) => Ok(()),
            };
            Made {
                made,
                finished,
                timing,
                picture: None,
            }
        });
        self.in_flight.push_back(InFlight {
            number: 0,
            name,
            reason: FrameReason::Reveal,
            started,
            after_turn: turn,
            hold: Some(hold),
            task,
        });
    }
}
