//! Line/focus/schedule judging, prompt budget computation, scheduled tick dispatch,
//! and room/insert plate generation for [`FrameWatch`].

use std::time::Instant;

use df_content::world_bible::Thing;

use crate::dev::DevError;
use crate::imagegen::{BackendLimits, GenerateRequestError};
use crate::movement::brief::BriefStyle;
use crate::persona::converse::Speaker;
use crate::persona::frame::{
    FrameAsk, FrameConfig, FrameJudgement, FrameMoment, FrameReason, FrameRequest,
};
use crate::persona::plate::{
    InsertRequest, Painting, RoomTurn, Shown, fit_pictures, image_limits, make_frame, make_insert,
    plate_request, reference_sheet_name,
};
use crate::world::InventoryItem;

use super::client::{
    KeeperDetails, SheetHome, append_inventory_sheets, ask_judge, insert_summary,
    keep_sheet_picture, keeper_details, mark, mark_dropped, place_sheet, sheet_of, sheets_at,
    shown_name,
};
use super::options::{
    INSERT_AVOID, INSERT_FRAMING, MAXIMUM_SCHEDULE_JUDGES, Schedule, needs_lead, picture_target,
    room_prompt, single_schedule, slot_due, slots_due,
};
use super::state::{FocusOn, FrameWatch, InFlight, Judging, Made};

impl FrameWatch {
    /// Takes `line` said by `speaker` into the lines since the newest frame, collects the frames
    /// that finished, and gives the frame judge's request when a new one may start: the most
    /// frames are not made yet, and fewer than `parallel` room frames or fewer than `parallel`
    /// inserts are being made (inserts have places of their own, so a close look is not lost to
    /// slow room frames: run 60 lost two). It is asked inside the hold too, since an inspection
    /// cuts in at once. While a line's judge is out no other is asked: the lines said meanwhile
    /// wait for the next one, so a quick exchange asks no judge a line.
    pub(in crate::persona) async fn line_request(
        &mut self,
        port: u16,
        speaker: &Speaker,
        (line, chosen): (&str, Option<&str>),
        transcript: &mut Vec<String>,
    ) -> Option<FrameRequest> {
        self.since
            .push(format!("{}: {}", speaker.display_name, line));
        self.housekeep(port, transcript).await;
        if !self.line_judge_wanted() {
            return None;
        }
        let request = self.request(port, FrameAsk::Line {}, transcript).await;
        Some(FrameRequest {
            chosen_item: chosen.map(str::to_owned),
            ..request
        })
    }

    /// Whether a line's judge may be asked: the most frames are not made yet, a room or an insert
    /// may still start, and no other line's judge is out.
    fn line_judge_wanted(&self) -> bool {
        self.made < self.options.maximum_frames
            && (self.rooms_in_flight() < self.options.parallel
                || self.inserts_in_flight() < self.options.parallel)
            && !self
                .judging
                .iter()
                .any(|judging| judging.reason == FrameReason::Line)
    }

    /// Cuts to an insert of what a close look at a found clue shows (`text`, said after line
    /// `turn`), captioned with it: the narrative engine's cue, so it starts whatever is being made.
    /// With `item`, the story's reference sheet of the thing, the close-up is drawn from the
    /// sheet's look, or is the sheet's own picture once it has one, so the thing looks the same
    /// each time; a sheet that cannot be read leaves the close-up to the clue's words.
    pub(in crate::persona) async fn focus(
        &mut self,
        port: u16,
        turn: u32,
        (item, text): (Option<&str>, &str),
        transcript: &mut Vec<String>,
    ) {
        self.housekeep(port, transcript).await;
        let sheet = match item {
            Some(item) => match sheet_of(port, item).await {
                Ok(Some(sheet)) => Some(sheet),
                Ok(None) => {
                    transcript.push(format!("  the story keeps no sheet {item}"));
                    None
                }
                Err(error) => {
                    transcript.push(format!("  the sheet of {item} is not read: {error}"));
                    None
                }
            },
            None => None,
        };
        let look = sheet
            .as_ref()
            .map_or_else(|| text.to_owned(), |sheet| sheet.look.clone());
        let focus = FocusOn {
            caption: text.to_owned(),
            sheet,
        };
        let request = self
            .request(port, FrameAsk::Focus { look }, transcript)
            .await;
        self.ask_later(port, turn, request, Some(focus));
    }

    /// Asks the frame judge `request` (after line `turn`) as an owned task, considered by the tick
    /// once it answers.
    pub(super) fn ask_later(
        &mut self,
        port: u16,
        turn: u32,
        request: FrameRequest,
        focus: Option<FocusOn>,
    ) {
        self.judging.push_back(Judging {
            turn,
            lines_judged: self.since.len(),
            asked: Instant::now(),
            reason: request.ask.reason(),
            focus,
            task: tokio::spawn(async move { ask_judge(port, &request).await }),
        });
    }

    /// What the watch does between lines: reports the frames that finished, gives the screen back
    /// to the room once an insert's hold is over, and when a slot of the schedule comes, asks for
    /// a frame of the room (the last line said was `turn`). A slot that comes while `parallel`
    /// room frames are being made (or the most are made) is missed, and the transcript, the host's
    /// `frame_schedule` line and the toolbar's timer say so. A watch of one room frame at a time
    /// owes its slot instead and starts none ahead (`single_schedule`).
    pub(in crate::persona) async fn on_tick(
        &mut self,
        port: u16,
        turn: u32,
        transcript: &mut Vec<String>,
    ) {
        self.sync_runtime_every(port, transcript).await;
        self.housekeep(port, transcript).await;
        self.take_judgements(port, turn, transcript).await;
        let every = self.every();
        let due = slots_due(self.began, every, self.next_slot, Instant::now());
        // A judge being asked is a room frame on its way.
        let coming = self.rooms_in_flight() + self.judging.len();
        let judge_free = self
            .judging
            .iter()
            .filter(|judging| judging.reason == FrameReason::Schedule)
            .count()
            < MAXIMUM_SCHEDULE_JUDGES;
        let last_asked = self.judging.back().map(|judging| judging.asked);
        let since_start = self
            .last_start
            .max(last_asked)
            .unwrap_or(self.began)
            .elapsed();
        let more = self.made < self.options.maximum_frames;
        // One room frame at a time: its slot waits for the frame before it and is then made up.
        let single = self.options.parallel == 1;
        let (may_start, missed) = if single {
            let free = coming == 0 && judge_free && more;
            let slot = single_schedule((due, self.owed_slot), free, every, since_start);
            self.owed_slot = slot.owed;
            (slot.start, slot.missed)
        } else {
            let may_start = due > 0 && judge_free && more && coming < self.options.parallel;
            (may_start, due.saturating_sub(u32::from(may_start)))
        };
        self.next_slot = self.next_slot.saturating_add(due);
        if missed > 0 {
            self.missed = self.missed.saturating_add(missed);
            transcript.push(format!(
                "  {missed} scheduled slot(s) missed after line {turn}: {} room frame(s) being \
                 made, {} made",
                self.rooms_in_flight(),
                self.made
            ));
        }
        let next = (!every.is_zero()).then(|| slot_due(self.began, every, self.next_slot));
        self.tell_schedule(port, Schedule::Running { due: next }, transcript)
            .await;
        let taking = self
            .room_making
            .map(|making| making + self.judge_taking.unwrap_or_default());
        let lead = !may_start
            && !single
            && self.made < self.options.maximum_frames
            && judge_free
            && coming < self.options.parallel
            && needs_lead(coming, taking, every, since_start);
        if lead {
            transcript.push(format!(
                "  a room frame starts ahead of its slot: {} being made, {} judged",
                self.rooms_in_flight(),
                self.judging.len()
            ));
        }
        if may_start || lead {
            let idle = self.since.is_empty() && self.last_schedule_turn == Some(turn);
            if idle && self.idle_schedules >= 2 {
                return;
            }
            if idle {
                self.idle_schedules = self.idle_schedules.saturating_add(1);
            } else {
                self.last_schedule_turn = Some(turn);
                self.idle_schedules = 1;
            }
            let request = self.request(port, FrameAsk::Schedule {}, transcript).await;
            self.ask_later(port, turn, request, None);
        }
    }

    /// Considers the judgements that came back, in the order they were asked, and counts how long
    /// each took into the average. A schedule judgement overtaken by a frame cued by a line since
    /// it was asked is dropped, and the lines said while a judge worked stay for the next
    /// judgement, never cleared unjudged.
    async fn take_judgements(&mut self, port: u16, turn: u32, transcript: &mut Vec<String>) {
        while let Some(index) = self
            .judging
            .iter()
            .position(|judging| judging.task.is_finished())
        {
            let Some(judging) = self.judging.remove(index) else {
                break;
            };
            Self::update_average(&mut self.judge_taking, judging.asked.elapsed());
            let judged = match judging.task.await {
                Ok(judged) => judged,
                Err(_) => {
                    transcript.push(format!(
                        "  frame judge asked after line {} stopped without an answer",
                        judging.turn
                    ));
                    continue;
                }
            };
            // A judgement of the room asked before a frame a line cued since judged lines that
            // frame has moved past (a focus is of its clue, whenever it answers).
            let room = judging.reason != FrameReason::Focus;
            if room && self.last_cued.is_some_and(|cued| cued > judging.asked) {
                transcript.push(format!(
                    "  frame judge asked after line {} dropped: a frame was cued since",
                    judging.turn
                ));
                continue;
            }
            let judged_lines = judging.lines_judged.min(self.since.len());
            let later = self.since.split_off(judged_lines);
            if judging.focus.is_some() {
                self.focus = judging.focus;
            }
            self.consider(port, judging.turn, judged, transcript).await;
            // Lines said while a line's judge worked are judged now, not at the next line (a
            // close look said as the talk stops would wait for the schedule).
            let fresh = !later.is_empty();
            self.since.extend(later);
            if judging.reason == FrameReason::Line && fresh && self.line_judge_wanted() {
                let request = self.request(port, FrameAsk::Line {}, transcript).await;
                self.ask_later(port, turn, request, None);
            }
        }
    }

    /// The frame judge's request for `ask`, over what the picture shows and the lines since, with
    /// the length its picture of the scene keeps to when the image backend bounds its text.
    async fn request(
        &self,
        port: u16,
        ask: FrameAsk,
        transcript: &mut Vec<String>,
    ) -> FrameRequest {
        let picture_target_characters = match ask {
            // A focus and a declaration ask no model: their picture is given.
            FrameAsk::Focus { .. } | FrameAsk::Declare { .. } => None,
            FrameAsk::Line {} | FrameAsk::Schedule {} => {
                self.picture_target(port, transcript).await
            }
        };
        FrameRequest {
            picture: self.picture.clone(),
            lines: self.since.clone(),
            speakers: self.speakers.clone(),
            gate_percent: self.options.gate_percent,
            model: self.options.judge_model.clone(),
            last_shot: self.last_shot.clone(),
            peak_percent: self.peak_percent,
            last_inspected: self.last_inspected.clone(),
            chosen_item: None,
            count: None,
            ask,
            picture_target_characters,
        }
    }

    /// The length the judge's picture of the scene keeps to (`picture_target`) when the host's
    /// image backend bounds its text (owner, 2026-11-09: about 900 characters on Forge); none for
    /// a backend without a bound, or when what it is measured with cannot be had, which the
    /// transcript says.
    async fn picture_target(&self, port: u16, transcript: &mut Vec<String>) -> Option<usize> {
        let limits = match image_limits(port).await {
            Ok(limits) => limits,
            Err(error) => {
                transcript.push(format!(
                    "  the frame judge is given no target length: {error}"
                ));
                return None;
            }
        };
        let maximum = limits.maximum_text_characters?;
        let sheets = match &self.options.place {
            Some(place) => match sheets_at(port, place).await {
                Ok(sheets) => sheets,
                Err(error) => {
                    transcript.push(format!("  the sheets of {place} are not read: {error}"));
                    Vec::new()
                }
            },
            None => Vec::new(),
        };
        match self.fixed_characters(&limits, &sheets) {
            Ok(fixed) => Some(picture_target(maximum, fixed)),
            Err(error) => {
                transcript.push(format!(
                    "  the frame judge is given no target length: {error}"
                ));
                None
            }
        }
    }

    /// How long the text of a room plate of this watch is with no picture of the scene, counted as
    /// the backend counts it: the house look, the longest built-in shot (and the built-in rule
    /// of an edit), the `sheets` at the place as `fit_pictures` attaches or describes them when
    /// every character has a reference sheet, the references' lines and the purpose's direction.
    pub(in crate::persona) fn fixed_characters(
        &self,
        limits: &BackendLimits,
        sheets: &[Thing],
    ) -> Result<usize, GenerateRequestError> {
        let style = BriefStyle::default();
        let config = FrameConfig::default();
        let shot_look = config
            .shots
            .iter()
            .map(|shot| shot.look.as_str())
            .max_by_key(|look| look.len())
            .unwrap_or_default();
        let base = self.options.edit.then_some(self.first_picture.as_str());
        let edit_rule = base.map(|_| config.edit_rule.as_str());
        let prompt = room_prompt(&style, edit_rule, shot_look, "");
        let people = self
            .characters
            .iter()
            .map(|character| reference_sheet_name(&character.name))
            .collect();
        let room = limits
            .maximum_pictures
            .saturating_sub(usize::from(base.is_some()));
        let painting = Painting {
            prompt: &prompt,
            avoid: &style.avoid,
            sheets,
        };
        let fitted = fit_pictures(room, people, sheets);
        let request = plate_request(&self.options.name, &painting, base, fitted);
        Ok(request.checked()?.sent_text(limits).encode_utf16().count())
    }

    /// Reports `judged` after line `turn` and starts the next frame when it calls for one: a focus
    /// or a new inspection at once (an inspection while fewer than `parallel` inserts are being
    /// made), a change past the gate or the schedule once the hold has passed.
    pub(in crate::persona) async fn consider(
        &mut self,
        port: u16,
        turn: u32,
        judged: Result<FrameJudgement, DevError>,
        transcript: &mut Vec<String>,
    ) {
        let judgement = match judged {
            Ok(judgement) => judgement,
            Err(error) => {
                transcript.push(format!("  frame judge failed after line {turn}: {error}"));
                return;
            }
        };
        let reason = match &judgement.ask {
            FrameAsk::Focus { .. } => FrameReason::Focus,
            _ if judgement.inspection => FrameReason::Inspection,
            ask => ask.reason(),
        };
        let when = match judgement.ask.reason() {
            FrameReason::Schedule => format!("on the schedule, after line {turn}"),
            FrameReason::Focus => format!("for a focus, after line {turn}"),
            FrameReason::Line | FrameReason::Inspection => format!("after line {turn}"),
            FrameReason::Declared => format!("for a declaration, after line {turn}"),
            FrameReason::Reveal => format!("for a revealed picture, after line {turn}"),
            FrameReason::Walk => format!("for a walk, after line {turn}"),
        };
        let changes: Vec<String> = judgement
            .changes
            .iter()
            .map(|change| {
                format!(
                    "{} {}: {}",
                    shown_name(&self.speakers, change.character.as_deref()),
                    change.kind,
                    change.now
                )
            })
            .collect();
        transcript.push(format!(
            "  frame judge {when}: {}% changed, {}% since the frame (gate {}){}",
            judgement.changed_percent,
            judgement.since_percent,
            judgement.gate_percent,
            if changes.is_empty() {
                String::new()
            } else {
                format!("; {}", changes.join("; "))
            }
        ));
        self.peak_percent = judgement.since_percent;
        // The last item looked at is told to the judge, which says whether a look is new; a line
        // with no close look keeps it (run 59 cut to the Verdant twice).
        if let Some(offered) = &judgement.inspecting {
            self.last_inspected = Some(offered.id.clone());
        }
        self.sync_screen_settings(judgement.show.clone());
        let held = self
            .last_start
            .is_some_and(|started| started.elapsed() < self.options.hold);
        let room_full = self.rooms_in_flight() >= self.options.parallel;
        let can_start = match reason {
            FrameReason::Focus
            | FrameReason::Declared
            | FrameReason::Reveal
            | FrameReason::Walk => true,
            FrameReason::Inspection => self.inserts_in_flight() < self.options.parallel,
            FrameReason::Line => !held && !room_full,
            // A slot of the schedule keeps the cadence: the hold never puts it off.
            FrameReason::Schedule => !room_full,
        };
        if !judgement.triggered || !can_start {
            return;
        }
        self.made += 1;
        let number = self.made;
        let name = format!("{}-{number}", self.options.name);
        let style = BriefStyle::default();
        // An insert is never an edit of the room: its rule keeps the people's faces as they are,
        // and an insert shows none (roam run 2: three of six were the wide plate with the person
        // still standing in it). It is painted anew from the item's look.
        let insert = reason.is_insert();
        let base = (self.options.edit && !insert).then(|| {
            if self.options.from_last {
                self.newest_picture.clone()
            } else {
                self.first_picture.clone()
            }
        });
        let prompt = room_prompt(
            &style,
            base.as_ref().map(|_| judgement.edit_rule.as_str()),
            &judgement.shot_look,
            &judgement.next_picture,
        );
        // An inspection is of an item offered here; a focus is of what its words describe.
        let offered = judgement
            .inspecting
            .clone()
            .filter(|_| reason == FrameReason::Inspection);
        // A focus is captioned with the clue's words, and drawn from its sheet when it has one.
        let focus = match &judgement.ask {
            FrameAsk::Focus { look } => Some(self.focus.take().unwrap_or_else(|| FocusOn {
                caption: look.clone(),
                sheet: None,
            })),
            FrameAsk::Line {} | FrameAsk::Schedule {} | FrameAsk::Declare { .. } => None,
        };
        let caption = focus.as_ref().map(|focus| focus.caption.clone());
        // A focus is drawn from the story's sheet of its thing; an inspection of a thing in sight
        // from the place's, so a second close look shows the same close-up.
        let sheet = match focus {
            Some(focus) => focus.sheet.map(|sheet| (sheet, SheetHome::Story)),
            None => offered
                .as_ref()
                .and_then(place_sheet)
                .map(|sheet| (sheet, SheetHome::Place)),
        };
        transcript.push(format!(
            "  frame {number} ({name}) started {when}, {}, shot {}{}{}",
            reason.key(),
            judgement.shot,
            offered
                .as_ref()
                .map_or_else(String::new, |offered| format!(" on {}", offered.name)),
            base.as_deref().map_or_else(
                || ", painted anew".to_owned(),
                |base| format!(", editing {base}")
            )
        ));
        // Show the updating spinner whenever any scene update (scheduled or cued) is in flight;
        // `collect` restores the title once `in_flight` empties.
        self.ensure_spinner(port, transcript).await;
        let since_start = self.last_start.unwrap_or(self.began).elapsed();
        if let Err(error) = mark(
            port,
            &name,
            (FrameMoment::Started, reason),
            since_start,
            None,
        )
        .await
        {
            transcript.push(format!("  frame {number} start not recorded: {error}"));
        }
        let characters = self.characters.clone();
        let task_name = name.clone();
        // A close-up is framed as the item alone filling the picture.
        let prompt = if insert {
            format!("{prompt} {INSERT_FRAMING}")
        } else {
            prompt
        };
        // A room frame is painted anew, so it is shown how each thing in sight looks, from the
        // story's reference sheets of the place (owner, 2026-11-08: item details kept from plate
        // to plate; a wheel came back as a different object): a sheet's close-up is attached as
        // a picture when there is room, and a sheet without one is told in words (owner,
        // 2026-11-09).
        let mut sheets = match (&self.options.place, insert) {
            (Some(place), false) => match sheets_at(port, place).await {
                Ok(sheets) => sheets,
                Err(error) => {
                    transcript.push(format!("  the sheets of {place} are not read: {error}"));
                    Vec::new()
                }
            },
            _ => Vec::new(),
        };
        // Then what the people hold that the judge says the picture shows, in its order; a
        // missing sheet is told in words and asked for.
        if !insert && !judgement.items_in_view.is_empty() {
            let shown: Vec<(String, InventoryItem)> = judgement
                .items_in_view
                .iter()
                .map(|shown| (shown.owner.clone(), shown.item.clone()))
                .collect();
            append_inventory_sheets(
                port,
                self.characters.len() + sheets.len(),
                base.is_some(),
                shown,
                &mut sheets,
                transcript,
            )
            .await;
        }
        let mut avoid = style.avoid;
        if insert {
            avoid.extend(INSERT_AVOID.map(str::to_owned));
        }
        let screen = self.screen.clone();
        let insert_hold = self.insert_hold();
        let show = self.show.clone();
        // An insert takes the cast of the newest room picture, the one it cuts away from, and
        // waits for no room frame; a room frame waits for its slot (`claim_room`).
        let cut = insert.then(|| (self.cast_picture.clone(), offered, caption, sheet));
        let cast_from = Some(self.cast_picture.clone());
        let started = Instant::now();
        let task = tokio::spawn(async move {
            let made = match cut {
                Some((room, offered, caption, sheet)) => {
                    // The insert waits for the details of an item its keeper knows: a failed
                    // backfill still cuts to the item, from the judge's picture alone, and says
                    // so. A thing in sight has no keeper; its look is in the judge's picture.
                    let kept = offered
                        .as_ref()
                        .and_then(|offered| Some((offered.keeper.as_deref()?, offered)));
                    let details = match kept {
                        Some((keeper, offered)) => {
                            Some(keeper_details(port, keeper, offered, &show).await)
                        }
                        None => None,
                    };
                    let prompt = match &details {
                        Some(Ok(KeeperDetails::Added(details))) if !details.is_empty() => {
                            format!("{prompt} {} {}", show.detail_lead, details.join(" "))
                        }
                        _ => prompt,
                    };
                    let drawn = sheet
                        .as_ref()
                        .and_then(|(sheet, _)| sheet.picture.as_deref());
                    let request = InsertRequest {
                        name: &task_name,
                        prompt: &prompt,
                        avoid: &avoid,
                        drawn,
                        room: &room,
                        caption: caption.as_deref(),
                        caption_title: sheet.as_ref().map(|(sheet, _)| sheet.name.as_str()),
                        hold: insert_hold,
                    };
                    let inserted = make_insert(port, &screen, request).await;
                    // A close-up drawn now is kept on its sheet, so the next one is the same.
                    let kept = match (&inserted, &sheet) {
                        (Ok((_, picture, _)), Some((sheet, home))) if sheet.picture.is_none() => {
                            keep_sheet_picture(port, *home, &sheet.id, picture)
                                .await
                                .err()
                        }
                        _ => None,
                    };
                    inserted.map(|(summary, _, captioned)| Shown {
                        own_cast: false,
                        on_screen: true,
                        dropped: None,
                        making: None,
                        summary: match kept {
                            None => insert_summary(summary, offered.as_ref(), details),
                            Some(error) => format!(
                                "{}; its sheet did not keep the picture: {error}",
                                insert_summary(summary, offered.as_ref(), details)
                            ),
                        },
                        captioned,
                    })
                }
                None => {
                    let painting = Painting {
                        prompt: &prompt,
                        avoid: &avoid,
                        sheets: &sheets,
                    };
                    make_frame(
                        port,
                        &task_name,
                        &painting,
                        characters,
                        base.as_deref(),
                        RoomTurn {
                            number,
                            screen,
                            cast_from,
                            cued: reason == FrameReason::Line,
                            emergency: None,
                        },
                    )
                    .await
                }
            };
            let finished = Instant::now();
            let timing = match &made {
                Ok(shown) if shown.on_screen => {
                    let took = finished - started;
                    mark(port, &task_name, (FrameMoment::Shown, reason), took, None).await
                }
                Ok(Shown {
                    dropped: Some(why), ..
                }) => mark_dropped(port, &task_name, reason, finished - started, *why).await,
                Ok(_) | Err(_) => Ok(()),
            };
            Made {
                made,
                finished,
                timing,
                picture: None,
            }
        });
        // An insert is a cut to the item: the next frame starts again from the room as it was. A
        // focus is no judgement of the lines: they wait, as they were, for the next room frame.
        if reason != FrameReason::Focus {
            if !insert {
                self.picture = judgement.next_picture;
            }
            self.last_shot = Some(judgement.shot);
            // The judges still out count from the lines after those cleared.
            self.clear_since_lines();
        }
        self.last_start = Some(started);
        if reason == FrameReason::Line {
            self.last_cued = Some(started);
        }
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
}
