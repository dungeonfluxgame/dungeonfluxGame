//! `FrameWatch` state, lifecycle (`new`, `Drop`, `leave`, `finish`), screen housekeeping,
//! schedule reporting, runtime interval syncing, and in-flight frame collection.

use std::collections::VecDeque;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;

use df_content::world_bible::Thing;
use df_playground::lobby::model::SceneTitle;
use df_types::saturating_millis;

use crate::dev::DevError;
use crate::dev_client::{get_json, post_json, reply_value};
use crate::locate::request::CharacterRequest;
use crate::persona::converse::Speaker;
use crate::persona::frame::{
    DroppedWhy, FrameEveryReply, FrameJudgement, FrameMoment, FrameReason, FrameScheduleRequest,
    FrameTimingReply, PERSONA_FRAME_EVERY, PERSONA_FRAME_SCHEDULE, ShowSettings,
};
use crate::persona::plate::{
    Captioned, PlateFailure, SharedScreen, Shown, claim_after_insert, claim_after_reveal,
    put_caption_back, put_title_back, show_with_cast, start_spinner,
};

use super::client::{mark, mark_dropped};
use super::options::{FrameOptions, RUNTIME_EVERY_POLL, Schedule, slot_due};

/// A frame being made: its number, why it is made (an insert, a cut to one thing, or a frame of
/// the room), when it started and after which line, and the task.
pub(super) struct InFlight {
    pub(super) number: u32,
    pub(super) name: String,
    pub(super) reason: FrameReason,
    pub(super) started: Instant,
    pub(super) after_turn: u32,
    /// How long it holds the screen when that is not the insert hold (a revealed picture).
    pub(super) hold: Option<Duration>,
    pub(super) task: JoinHandle<Made>,
}

/// What making a frame came to, when it finished (for a frame made, when it went on screen), and
/// whether its `shown` moment was recorded.
pub(super) struct Made {
    pub(super) made: Result<Shown, PlateFailure>,
    pub(super) finished: Instant,
    pub(super) timing: Result<(), DevError>,
    /// The picture that went up, when it is not the frame's own name (a declared plate made again).
    pub(super) picture: Option<String>,
}

/// A frame judge asked and not answered yet (on the schedule, after a line, or for a focus), owned
/// by the watch so it stops with it. The watch never waits on one: it is asked beside the frames
/// being made and the lines read (dungeon run 8: awaited in the tick, a judge's minute let a frame
/// start only once a minute; dungeon run 13: awaited after each line, five judges in a row held
/// the ticks for 340 s, then twelve frames started at once and the screen went unchanged 307 s).
// TODO(DEV-12): a test that a slow judge holds back no tick, start or later line.
pub(super) struct Judging {
    /// The last line said when it was asked, and how many lines since the newest frame it was
    /// shown: those said after are kept for the next judgement.
    pub(super) turn: u32,
    pub(super) lines_judged: usize,
    pub(super) asked: Instant,
    /// What it was asked for: a line, the schedule or a focus.
    pub(super) reason: FrameReason,
    /// The clue a focus judge was asked for, put back for its frame when it answers.
    pub(super) focus: Option<FocusOn>,
    pub(super) task: JoinHandle<Result<FrameJudgement, DevError>>,
}

/// The insert on screen: its frame name, why it was made, and when it went up.
pub(super) struct InsertUp {
    pub(super) name: String,
    pub(super) reason: FrameReason,
    pub(super) shown: Instant,
    /// How long it holds the screen when that is not the insert hold (a revealed picture).
    pub(super) hold: Option<Duration>,
}

/// A focus on a found clue: the words it is captioned with, and the story's reference sheet of
/// the thing when it has one.
#[derive(Debug, Clone)]
pub(super) struct FocusOn {
    pub(super) caption: String,
    pub(super) sheet: Option<Thing>,
}

/// The state of the frames of one conversation.
pub(in crate::persona) struct FrameWatch {
    pub(super) options: FrameOptions,
    pub(super) speakers: Vec<Speaker>,
    pub(super) characters: Vec<CharacterRequest>,
    /// The scene's picture as the talk began, and the newest frame shown.
    pub(super) first_picture: String,
    pub(super) newest_picture: String,
    /// The frame number of the newest picture (0: the scene's own).
    pub(super) newest_number: u32,
    /// The newest picture whose own scan names the whole cast: a frame or insert that leaves
    /// someone out is shown with its cast, so nobody leaves the scene because of the camera.
    pub(super) cast_picture: String,
    /// What the newest frame shows, in words.
    pub(super) picture: String,
    /// The lines said since the newest frame was judged, as `Name: line`.
    pub(super) since: Vec<String>,
    pub(super) made: u32,
    /// The camera shot of the newest frame, so the judge can vary the next one.
    pub(super) last_shot: Option<String>,
    /// The most change any judgement saw since the newest frame: the change since a picture only
    /// grows as more is said, so a quiet line never lowers it.
    pub(super) peak_percent: u8,
    /// The frames being made, oldest first.
    pub(super) in_flight: VecDeque<InFlight>,
    /// When the last picture went up and until when an insert holds the screen, shared with the
    /// frames being made.
    pub(super) screen: SharedScreen,
    /// The scene's title before the spinner, while frames are being made.
    pub(super) title_before: Option<Option<SceneTitle>>,
    pub(super) last_start: Option<Instant>,
    /// The item last said to be looked at closely, so the same look makes no second insert until
    /// another item is looked at.
    pub(super) last_inspected: Option<String>,
    /// The insert on screen.
    pub(super) insert_up: Option<InsertUp>,
    /// The emergency plate on screen, until its hold is over.
    pub(super) declared_up: Option<InsertUp>,
    /// How many pictures the library already held have been shown (`reveal`), for their names.
    pub(super) reveals: u32,
    /// The caption an insert's clue replaced on the caption bar, while the clue is up.
    pub(super) captioned: Option<Captioned>,
    /// When the watch began, and when it last asked for a frame on the schedule.
    pub(super) began: Instant,
    /// The schedule's next slot, and how many slots came while `parallel` room frames were being
    /// made (or the most were made), so none could start.
    pub(super) next_slot: u32,
    pub(super) missed: u32,
    /// A slot that came while a watch making one room frame at a time could not start its frame,
    /// still to be made up (`single_schedule`).
    pub(super) owed_slot: bool,
    /// The schedule last told the host (its interval, when the next slot is due and the slots
    /// missed), so it is told only a change.
    pub(super) told_schedule: Option<(Duration, Option<Instant>, u32)>,
    /// How frames are shown, from the newest judgement (`frames.json` `show`).
    pub(super) show: ShowSettings,
    /// The focus asked for and not yet started: its caption and the thing's reference sheet.
    pub(super) focus: Option<FocusOn>,
    /// How long a room frame takes to make, as the frames made so far averaged it: frames are
    /// started ahead of the schedule so one is ready at each slot (`needs_lead`).
    pub(super) room_making: Option<Duration>,
    /// The judges asked on the schedule and not answered yet, oldest first, and how long one takes
    /// to answer, averaged as `room_making` is: a scheduled frame takes both.
    pub(super) judging: VecDeque<Judging>,
    pub(super) judge_taking: Option<Duration>,
    /// When a room frame was last started on a line's cue: a schedule judge asked before it
    /// judged a picture that frame has replaced (an insert replaces no room picture).
    pub(super) last_cued: Option<Instant>,
    /// Runtime override for the scheduled scene-update interval, polled from
    /// `GET /dev/persona/frame/every`.
    pub(super) runtime_every: Option<Duration>,
    /// When the watch last polled `GET /dev/persona/frame/every`.
    pub(super) last_every_poll: Option<Instant>,
    /// Turn number when the last scheduled frame was requested, and how many consecutive
    /// scheduled frames have fired with no new lines or turns since then.
    pub(super) last_schedule_turn: Option<u32>,
    pub(super) idle_schedules: u32,
}

/// A conversation that ends early (a turn failed) drops its watch: the frames still being made
/// are stopped, so no picture lands after the talk and nothing runs unowned.
impl Drop for FrameWatch {
    fn drop(&mut self) {
        for frame in &self.in_flight {
            frame.task.abort();
        }
        for judging in &self.judging {
            judging.task.abort();
        }
    }
}

impl FrameWatch {
    /// A watch over the scene whose backdrop is `picture`, with these speakers.
    pub(in crate::persona) fn new(
        options: FrameOptions,
        speakers: &[Speaker],
        picture: &str,
    ) -> Self {
        let people: Vec<String> = speakers
            .iter()
            .map(|speaker| format!("a person ({})", speaker.job))
            .collect();
        let described = options.scene.clone().unwrap_or_else(|| {
            format!("The scene as the talk begins, with {}.", people.join("; "))
        });
        let characters = speakers
            .iter()
            .map(|speaker| CharacterRequest {
                name: speaker.id.clone(),
                display_name: Some(speaker.display_name.clone()),
                description: Some(speaker.job.clone()),
                portrait: None,
            })
            .collect();
        Self {
            options,
            speakers: speakers.to_vec(),
            characters,
            first_picture: picture.to_owned(),
            newest_picture: picture.to_owned(),
            newest_number: 0,
            cast_picture: picture.to_owned(),
            picture: described,
            since: Vec::new(),
            made: 0,
            last_shot: None,
            peak_percent: 0,
            in_flight: VecDeque::new(),
            screen: SharedScreen::default(),
            title_before: None,
            last_start: None,
            last_inspected: None,
            insert_up: None,
            declared_up: None,
            reveals: 0,
            captioned: None,
            began: Instant::now(),
            next_slot: 0,
            missed: 0,
            owed_slot: false,
            told_schedule: None,
            show: ShowSettings::default(),
            focus: None,
            room_making: None,
            judging: VecDeque::new(),
            judge_taking: None,
            last_cued: None,
            runtime_every: None,
            last_every_poll: None,
            last_schedule_turn: None,
            idle_schedules: 0,
        }
    }

    /// Takes something that happens at the table into the lines since the newest frame: unlike
    /// talk, it is seen.
    pub(in crate::persona) fn note_event(&mut self, what: &str) {
        self.since.push(format!("(Happening now: {what})"));
    }

    /// Collects completed frames and ends any insert or declared plate whose hold has elapsed.
    pub(super) async fn housekeep(&mut self, port: u16, transcript: &mut Vec<String>) {
        self.collect(port, false, transcript).await;
        self.end_insert(port, false, transcript).await;
        self.end_declared(port, false, transcript).await;
    }

    /// Stores `show` settings and mirrors `minimum_shown` and `room_every` into the shared screen.
    pub(super) fn sync_screen_settings(&mut self, show: ShowSettings) {
        self.show = show;
        let mut screen = self.screen.lock().unwrap_or_else(PoisonError::into_inner);
        screen.minimum_shown = Duration::from_secs(self.show.minimum_shown_seconds);
        screen.room_every = self.every();
    }

    /// Starts the scene spinner when no frame is yet in flight and no saved title is held.
    pub(super) async fn ensure_spinner(&mut self, port: u16, transcript: &mut Vec<String>) {
        if self.in_flight.is_empty() && self.title_before.is_none() {
            match start_spinner(port).await {
                Ok(before) => self.title_before = Some(before),
                Err(error) => transcript.push(format!("  spinner not shown: {error}")),
            }
        }
    }

    /// Clears buffered lines since the newest frame, rebasing any still-pending judges' counts
    /// and resetting peak change.
    pub(super) fn clear_since_lines(&mut self) {
        let cleared = self.since.len();
        self.since.clear();
        for judging in &mut self.judging {
            judging.lines_judged = judging.lines_judged.saturating_sub(cleared);
        }
        self.peak_percent = 0;
    }

    /// Updates a 3:1 exponential moving average duration slot.
    pub(super) fn update_average(slot: &mut Option<Duration>, sample: Duration) {
        *slot = Some(match *slot {
            Some(average) => (average * 3 + sample) / 4,
            None => sample,
        });
    }

    /// The talk has moved on (the watch's input ended: play left the place): the frames still
    /// being made are of a place nobody is at, so they are dropped, never shown (dungeon run 5:
    /// waiting for them kept the party in the last place for minutes after they set off). What
    /// finished is reported; the title, a clue's caption and the schedule are put back, and an
    /// insert still up is left for the next place's picture to replace.
    pub(in crate::persona) async fn leave(&mut self, port: u16, transcript: &mut Vec<String>) {
        self.collect(port, false, transcript).await;
        self.stop_judging(transcript);
        for frame in self.in_flight.drain(..) {
            frame.task.abort();
            transcript.push(format!(
                "  frame {} ({}) dropped: the talk moved on before it was made",
                frame.number, frame.name
            ));
            let why = DroppedWhy::Abandoned;
            if let Err(error) = mark_dropped(
                port,
                &frame.name,
                frame.reason,
                frame.started.elapsed(),
                why,
            )
            .await
            {
                transcript.push(format!("  end of {} not recorded: {error}", frame.name));
            }
        }
        if let Some(before) = self.title_before.take()
            && let Err(error) = put_title_back(port, before).await
        {
            transcript.push(format!("  title not put back: {error}"));
        }
        self.insert_up = None;
        self.declared_ended(port, Instant::now(), transcript).await;
        self.restore_caption(port, transcript).await;
        self.tell_schedule(port, Schedule::Stopped, transcript)
            .await;
    }

    /// Waits for the frames being made and reports them, and brings the room back after an
    /// insert still on screen once it has been up for its whole hold.
    pub(in crate::persona) async fn finish(&mut self, port: u16, transcript: &mut Vec<String>) {
        self.stop_judging(transcript);
        self.collect(port, true, transcript).await;
        self.end_insert(port, true, transcript).await;
        self.end_declared(port, true, transcript).await;
        self.tell_schedule(port, Schedule::Stopped, transcript)
            .await;
    }

    /// Stops the schedule's judges not answered yet: the talk is over, so no frame is started.
    pub(super) fn stop_judging(&mut self, transcript: &mut Vec<String>) {
        for judging in self.judging.drain(..) {
            judging.task.abort();
            transcript.push(format!(
                "  frame judge asked after line {} dropped: the talk moved on",
                judging.turn
            ));
        }
    }

    /// Tells the host the schedule, for the toolbar's plate timer, when it changed.
    pub(super) async fn tell_schedule(
        &mut self,
        port: u16,
        schedule: Schedule,
        transcript: &mut Vec<String>,
    ) {
        let every = self.every();
        let (running, due) = match schedule {
            Schedule::Running { due } => (true, due),
            Schedule::Stopped => (false, None),
        };
        let told = running.then_some((every, due, self.missed));
        if running && told == self.told_schedule {
            return;
        }
        let request = FrameScheduleRequest {
            running,
            every_ms: saturating_millis(every),
            due_in_ms: due
                .map(|due| saturating_millis(due.saturating_duration_since(Instant::now()))),
            missed: self.missed,
        };
        let reply: Result<FrameTimingReply, DevError> =
            post_json(port, PERSONA_FRAME_SCHEDULE, &request).await;
        match reply.and_then(reply_value) {
            Ok(_) => self.told_schedule = told,
            Err(error) => transcript.push(format!("  schedule not told to the host: {error}")),
        }
    }

    /// Puts the newest room picture back after the insert on screen once it has been up for
    /// the insert hold; when `finishing`, waits out what is left of the hold first. The caption
    /// its clue replaced comes back first, so no clue's words lie over the room; a newer frame
    /// already up is left there.
    pub(super) async fn end_insert(
        &mut self,
        port: u16,
        finishing: bool,
        transcript: &mut Vec<String>,
    ) {
        let Some(up) = &self.insert_up else {
            return;
        };
        let shown = up.shown;
        let revealed = up.reason == FrameReason::Reveal;
        // A revealed picture with another behind it is replaced by that one at the end of its hold,
        // not by the room: the next one's report ends it.
        if revealed
            && self
                .in_flight
                .iter()
                .any(|frame| frame.reason == FrameReason::Reveal)
        {
            return;
        }
        let hold = up.hold.unwrap_or_else(|| self.insert_hold());
        let left = hold.saturating_sub(shown.elapsed());
        if !left.is_zero() {
            if !finishing {
                return;
            }
            tokio::time::sleep(left).await;
        }
        // A room frame that waited out the hold went up first: it ends the insert when it is
        // reported, and the clue's words leave with the insert at once.
        let room_back = if revealed {
            claim_after_reveal(&self.screen, shown).await
        } else {
            claim_after_insert(&self.screen, shown).await
        };
        self.restore_caption(port, transcript).await;
        if !room_back {
            return;
        }
        let room = self.newest_picture.clone();
        match show_with_cast(port, &room, &self.cast_picture).await {
            Ok(()) => {
                let up = shown.elapsed().as_secs_f32();
                transcript.push(format!("  back to {room} after the insert ({up:.1} s up)"));
            }
            Err((step, error)) => transcript.push(format!(
                "  {room} not put back after the insert at {}: {error}",
                step.key()
            )),
        }
        self.insert_ended(port, Instant::now(), transcript).await;
    }

    /// Records that the insert on screen gave the screen up at `ended`.
    async fn insert_ended(&mut self, port: u16, ended: Instant, transcript: &mut Vec<String>) {
        let Some(up) = self.insert_up.take() else {
            return;
        };
        let took = ended.saturating_duration_since(up.shown);
        if let Err(error) = mark(port, &up.name, (FrameMoment::Ended, up.reason), took, None).await
        {
            transcript.push(format!("  end of insert {} not recorded: {error}", up.name));
        }
    }

    /// Records that the emergency plate on screen has been up for its whole hold (`ended`); when
    /// `finishing`, waits out what is left of the hold first. The screen is not changed: the room's
    /// plates go on from here by their own rules.
    pub(super) async fn end_declared(
        &mut self,
        port: u16,
        finishing: bool,
        transcript: &mut Vec<String>,
    ) {
        let Some(up) = &self.declared_up else {
            return;
        };
        let left = self.declare_hold().saturating_sub(up.shown.elapsed());
        if !left.is_zero() {
            if !finishing {
                return;
            }
            tokio::time::sleep(left).await;
        }
        self.declared_ended(port, Instant::now(), transcript).await;
    }

    /// Records that the emergency plate on screen gave up the screen's hold at `ended`.
    async fn declared_ended(&mut self, port: u16, ended: Instant, transcript: &mut Vec<String>) {
        let Some(up) = self.declared_up.take() else {
            return;
        };
        let took = ended.saturating_duration_since(up.shown);
        if let Err(error) = mark(port, &up.name, (FrameMoment::Ended, up.reason), took, None).await
        {
            transcript.push(format!(
                "  end of declared plate {} not recorded: {error}",
                up.name
            ));
        }
    }

    /// Puts back the caption an insert's clue replaced, when one is up.
    async fn restore_caption(&mut self, port: u16, transcript: &mut Vec<String>) {
        let Some(captioned) = self.captioned.take() else {
            return;
        };
        if let Err(error) = put_caption_back(port, captioned.before).await {
            transcript.push(format!("  caption not put back after the insert: {error}"));
        }
    }

    /// Counts a room frame's making time into the average (each new one a quarter of it).
    fn made_room(&mut self, making: Option<Duration>) {
        if let Some(making) = making {
            Self::update_average(&mut self.room_making, making);
        }
    }

    /// The room frames being made.
    pub(super) fn rooms_in_flight(&self) -> usize {
        self.in_flight
            .iter()
            .filter(|frame| !frame.reason.is_insert() && frame.reason != FrameReason::Declared)
            .count()
    }

    /// The inserts being made: a pool of `parallel` beside the room frames, so a close look is
    /// not lost while another insert is still being made (run 62 lost two).
    pub(super) fn inserts_in_flight(&self) -> usize {
        self.in_flight
            .iter()
            .filter(|frame| frame.reason.is_insert())
            .count()
    }

    /// How long an emergency plate holds the screen: the command's `declare_hold=`, or the
    /// settings'.
    pub(super) fn declare_hold(&self) -> Duration {
        self.options
            .declare_hold
            .unwrap_or(Duration::from_secs(self.show.declare_hold_seconds))
    }

    /// How long an insert stays up: the command's `insert_hold=`, or the settings'.
    pub(super) fn insert_hold(&self) -> Duration {
        self.options
            .insert_hold
            .unwrap_or(Duration::from_secs(self.show.insert_hold_seconds))
    }

    /// Polls `GET /dev/persona/frame/every` periodically so runtime adjustments to the scene-update
    /// timer take effect immediately without restarting the watch.
    pub(super) async fn sync_runtime_every(&mut self, port: u16, transcript: &mut Vec<String>) {
        if self
            .last_every_poll
            .is_some_and(|at| at.elapsed() < RUNTIME_EVERY_POLL)
        {
            return;
        }
        self.last_every_poll = Some(Instant::now());
        let reply: Result<FrameEveryReply, DevError> = get_json(port, PERSONA_FRAME_EVERY).await;
        let Ok(state) = reply.and_then(reply_value) else {
            return;
        };
        let next_override = state.override_every_ms.map(Duration::from_millis);
        if next_override == self.runtime_every {
            return;
        }
        let previous = self.every();
        self.runtime_every = next_override;
        let current = self.every();
        if current != previous {
            self.began = Instant::now();
            self.next_slot = 1;
            if current.is_zero() {
                transcript.push("  scene-update timer paused at runtime".to_owned());
            } else {
                transcript.push(format!(
                    "  scene-update timer adjusted at runtime to {} s",
                    current.as_secs()
                ));
            }
            let next = (!current.is_zero()).then(|| slot_due(self.began, current, self.next_slot));
            self.tell_schedule(port, Schedule::Running { due: next }, transcript)
                .await;
        }
    }

    /// How long after the last frame started one starts on the schedule: the runtime override,
    /// else the command's `every=`, else the settings'.
    pub(super) fn every(&self) -> Duration {
        self.runtime_every
            .or(self.options.every)
            .unwrap_or(Duration::from_secs(self.show.every_seconds))
    }

    /// Reports the frames that finished, oldest first (all of them when `wait`; an insert that
    /// finished before a slower room frame is reported at once), and puts the scene's title back
    /// once none is being made.
    pub(super) async fn collect(&mut self, port: u16, wait: bool, transcript: &mut Vec<String>) {
        let mut index = 0;
        while index < self.in_flight.len() {
            if (wait || self.in_flight[index].task.is_finished())
                && let Some(frame) = self.in_flight.remove(index)
            {
                self.report(port, frame, transcript).await;
            } else {
                index += 1;
            }
        }
        if self.in_flight.is_empty()
            && let Some(before) = self.title_before.take()
            && let Err(error) = put_title_back(port, before).await
        {
            transcript.push(format!("  title not put back: {error}"));
        }
    }

    async fn report(&mut self, port: u16, frame: InFlight, transcript: &mut Vec<String>) {
        let made = frame.task.await;
        let waited = frame.started.elapsed().as_secs_f32();
        match made {
            Ok(Made {
                made: Ok(shown),
                finished,
                timing,
                picture,
            }) => {
                if let Err(error) = timing {
                    transcript.push(format!(
                        "  frame {} shown, not recorded: {error}",
                        frame.number
                    ));
                }
                // An insert is a cut away from the room: the room stays the newest picture. One
                // that replaced an insert ended that one; a clue's caption stays with the clue
                // first shown (the caption before it is the one to put back), and an insert with
                // no caption shows no clue's words.
                if frame.reason.is_insert() {
                    transcript.push(format!("  {}", shown.summary));
                    self.insert_ended(port, finished, transcript).await;
                    match shown.captioned {
                        Some(captioned) => {
                            self.captioned.get_or_insert(captioned);
                        }
                        None => self.restore_caption(port, transcript).await,
                    }
                    self.insert_up = Some(InsertUp {
                        name: frame.name.clone(),
                        reason: frame.reason,
                        shown: finished,
                        hold: frame.hold,
                    });
                } else if !shown.on_screen {
                    // An emergency plate jumped the queue: its making time says nothing of a
                    // room plate's.
                    if frame.reason != FrameReason::Declared {
                        self.made_room(shown.making);
                    }
                    transcript.push(format!("  {}", shown.summary));
                } else {
                    if frame.reason == FrameReason::Declared {
                        // A declaration that goes up ends the one before it, and holds the screen.
                        self.declared_ended(port, finished, transcript).await;
                        self.declared_up = Some(InsertUp {
                            name: frame.name.clone(),
                            reason: frame.reason,
                            shown: finished,
                            hold: None,
                        });
                    } else {
                        self.made_room(shown.making);
                    }
                    // A plate older than one already up fills a slot, but the newest picture (the
                    // base of an edit, the room an insert goes back to) only moves forward.
                    if frame.number > self.newest_number {
                        self.newest_number = frame.number;
                        self.newest_picture =
                            picture.unwrap_or_else(|| format!("{}.png", frame.name));
                    }
                    if shown.own_cast && frame.number >= self.newest_number {
                        self.cast_picture = self.newest_picture.clone();
                    } else {
                        transcript.push(format!("  {}", shown.summary));
                    }
                    self.restore_caption(port, transcript).await;
                    self.insert_ended(port, finished, transcript).await;
                }
                transcript.push(format!(
                    "  frame {} ({}) shown {waited:.1} s after it started at line {}",
                    frame.number, frame.name, frame.after_turn
                ));
            }
            Ok(Made {
                made: Err((step, error)),
                finished,
                ..
            }) => {
                transcript.push(format!(
                    "  frame {} ({}) failed at {} after {waited:.1} s: {error}",
                    frame.number,
                    frame.name,
                    step.key()
                ));
                let took = finished - frame.started;
                if let Err(error) = mark(
                    port,
                    &frame.name,
                    (FrameMoment::Failed, frame.reason),
                    took,
                    None,
                )
                .await
                {
                    transcript.push(format!(
                        "  frame {} failure not recorded: {error}",
                        frame.number
                    ));
                }
            }
            Err(_) => {
                transcript.push(format!(
                    "  frame {} ({}) stopped without an answer",
                    frame.number, frame.name
                ));
                let why = DroppedWhy::Abandoned;
                if let Err(error) = mark_dropped(
                    port,
                    &frame.name,
                    frame.reason,
                    frame.started.elapsed(),
                    why,
                )
                .await
                {
                    transcript.push(format!("  end of {} not recorded: {error}", frame.name));
                }
            }
        }
    }
}
