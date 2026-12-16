//! What the table asks each seat and what the seats say back, and the lines the table has heard.
//!
//! A runner sets a seat's ask (a prompt and suggested lines) and waits for its next line; the
//! seat's phone answers with a line of its own words, which goes to the seat's inbox as written and
//! ends the ask. The lines the table heard (every character's spoken line and the narrator's) are
//! kept, oldest first, for the phones' story. All of it lives in memory: a host restart forgets it,
//! and a runner sets its ask again. Every list is bounded (`limits`).
//!
//! An ask may go to several seats at once (a party ask): it is one ask, with one id, shown on every
//! seat asked. The first seat to answer it answers for the party: the ask ends on every seat, and
//! each other seat keeps who answered and what they said (`answered_of`) until its next ask.

use std::collections::{BTreeMap, VecDeque};

use df_playground::fixture::RollView;
use df_playground::seat::wire::{
    AskKind, SayKind, SeatAction, SeatAsk, SeatIntentReply, SeatOutcome, SeatThought, StoryLine,
    SuggestedLine,
};

use super::key::KeyHash;
use super::request::SeatError;
use crate::limits::{MAXIMUM_INBOX_LINES, MAXIMUM_SAID_IDS, MAXIMUM_STORY_LINES};

/// A line a seat said, waiting for the runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InboxLine {
    /// The ask the line answers; none for talk.
    pub(crate) ask: Option<u64>,
    pub(crate) kind: SayKind,
    /// The thing of the ask's card the answer is, by id.
    pub(crate) thing: Option<String>,
    pub(crate) text: String,
    /// The character the line is said to, by persona id.
    pub(crate) to: Option<String>,
    /// Optional canonical atlas `place_id` when the line originates from Map "Go here" travel
    /// (`V-UI04`), carried out-of-band so player-facing text never shows `[place_id=...]`.
    pub(crate) travel_place_id: Option<String>,
    /// When the line was taken, in milliseconds since the Unix epoch (the host's wall clock), so a
    /// runner measures how long it waited.
    pub(crate) at_ms: u64,
}

/// A spell a seat's hero cast (`SeatAction::Cast`), for the runner to narrate: the spell's id and
/// name, the level it was cast at (0 for a cantrip), whether as a Ritual, and what it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CastNote {
    pub(crate) spell: String,
    pub(crate) name: String,
    pub(crate) level: u8,
    pub(crate) ritual: bool,
    pub(crate) summary: String,
    /// The casting time of the grant used (Pact of the Chain's Magic action).
    pub(crate) casting_time: String,
    /// The short key of the ability the cast used.
    pub(crate) ability: String,
    /// What the grant restricts the cast to (Armor of Shadows: on yourself only).
    pub(crate) restriction: Option<String>,
}

/// What waits in a seat's inbox for the runner: a line it said, a spell its hero cast, or that
/// its player left the game (`SeatTalk::leave`), so the narrator writes the hero out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InboxEntry {
    Line(InboxLine),
    Cast { note: CastNote, at_ms: u64 },
    Left { at_ms: u64 },
}

impl InboxEntry {
    /// When the host took it, in milliseconds since the Unix epoch.
    fn at_ms(&self) -> u64 {
        match self {
            Self::Line(line) => line.at_ms,
            Self::Cast { at_ms, .. } | Self::Left { at_ms } => *at_ms,
        }
    }

    /// Whether it is talk (a line of the seat's own, not an answer).
    fn is_talk(&self) -> bool {
        matches!(self, Self::Line(line) if line.kind == SayKind::Talk)
    }
}

/// A line a seat says (`SeatAction::Answer` or `SeatAction::Talk`): an answer to the ask `ask`
/// (the one the phone showed) or talk of its own, said to `to` when it names someone, about the
/// thing `thing` of a card when it is a card's line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) text: String,
    pub(crate) to: Option<String>,
    pub(crate) kind: SayKind,
    pub(crate) thing: Option<String>,
    pub(crate) ask: Option<u64>,
}

/// What a runner asks a seat: the kind of answer, the prompt, the suggested lines and a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Asking {
    pub(crate) kind: AskKind,
    pub(crate) prompt: String,
    pub(crate) cards: Vec<SuggestedLine>,
    pub(crate) note: Option<String>,
}

/// A party ask answered from another seat: the ask, the seat that answered and its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Answered {
    pub(crate) ask: u64,
    pub(crate) seat: u64,
    pub(crate) said: String,
}

/// One line of the table's heard transcript, saved beside a paused adventure and replayed on
/// resume.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedLine {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) speaker: Option<String>,
    pub(crate) text: String,
}

/// A line the table heard: by a character (its id) or the narrator. When `seat_only` is `Some`,
/// only that seat's phone sees the verbatim line (`V-PRIV01`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Heard {
    id: u64,
    speaker: Option<String>,
    text: String,
    seat_only: Option<u64>,
}

/// What one of a seat's actions came to, kept for a repeat: the key that held the seat and did
/// it, the action as sent, and its outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Receipt {
    holder: KeyHash,
    action: SeatAction,
    outcome: SeatOutcome,
}

/// The answer to `action`, a repeat of the id of `before`: the same outcome, or `said_changed`
/// when the id came with another body.
fn repeat_of(before: &Receipt, action: &SeatAction) -> Result<SeatOutcome, SeatError> {
    if before.action == *action {
        Ok(before.outcome.clone())
    } else {
        Err(SeatError::SaidChanged {
            said: action.said(),
        })
    }
}

/// Whether a seat action may start (`SeatTalk::begin`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Begun {
    /// Its id was taken before: what it came to, or why the repeat is refused (`said_changed`,
    /// `in_flight`).
    Before(Result<SeatOutcome, SeatError>),
    /// It is being done now.
    Started,
}

/// The asks, the inboxes and the lines heard.
#[derive(Debug, Default)]
pub(crate) struct SeatTalk {
    asks: BTreeMap<u64, SeatAsk>,
    /// The seats each party ask (an ask of more than one seat) went to, by the ask's id, while
    /// one of them still holds it.
    parties: BTreeMap<u64, Vec<u64>>,
    /// Each seat's party ask answered from another seat, until the seat's next ask.
    answered: BTreeMap<u64, Answered>,
    inboxes: BTreeMap<u64, VecDeque<InboxEntry>>,
    /// Each seat's actions taken, with the key that held the seat when it took them, by the
    /// phone's id for them, with what they came to, oldest first: a repeat from the same key is
    /// answered from here (`done_before`), and another holder of the seat never is.
    said: BTreeMap<u64, VecDeque<Receipt>>,
    /// Each seat's actions being done now, by the phone's id for them (`begin` to `finish`).
    doing: BTreeMap<u64, std::collections::BTreeSet<u64>>,
    heard: VecDeque<Heard>,
    /// Each character's latest thought that may be shown, by persona id (kept while the host
    /// runs; none after a restart until the next perception).
    /// The seats whose players turned talking by voice on.
    stt_on: std::collections::BTreeSet<u64>,
    /// A word for each seat from the table (a runner's `players note`), shown until the next ask.
    notices: BTreeMap<u64, String>,
    /// Each seat's last called roll, by its id, with the card the shared screen showed for it once
    /// it showed one.
    rolls: BTreeMap<u64, (String, Option<RollView>)>,
    /// With each, the picture it was had on, when one.
    thoughts: BTreeMap<String, (Option<String>, SeatThought)>,
    /// The seat whose submitted `Answer` is actively resolving on the server until the next ask
    /// is posted (or cleared on leave/skip/reset).
    resolving_seat: Option<u64>,
    next_ask: u64,
    next_heard: u64,
}

impl SeatTalk {
    /// Talk whose first ask is numbered `first`: seeded from the wall clock at boot, so an ask id
    /// never repeats one an earlier host gave (a phone holding an old ask's id cannot answer a
    /// new one with it).
    pub(crate) fn seeded(first: u64) -> Self {
        Self {
            next_ask: first.saturating_sub(1),
            ..Self::default()
        }
    }

    /// The id the next ask gets.
    pub(crate) fn first_ask(&self) -> u64 {
        self.next_ask.saturating_add(1)
    }

    /// Keeps `thought`, had on `picture` (when one), as `persona`'s latest one a seat may show.
    pub(crate) fn think(&mut self, persona: &str, picture: Option<String>, thought: SeatThought) {
        self.thoughts.insert(persona.to_owned(), (picture, thought));
    }

    /// `persona`'s latest thought a seat may show while `shown` is the room on the shared screen
    /// (none: whatever it shows): a thought had on another room is of a scene that has passed
    /// (the show after a road).
    pub(crate) fn thought_of(&self, persona: &str, shown: Option<&str>) -> Option<SeatThought> {
        self.thoughts
            .get(persona)
            .filter(|(picture, _)| match (picture, shown) {
                (Some(picture), Some(shown)) => picture == shown,
                _ => true,
            })
            .map(|(_, thought)| thought.clone())
    }

    /// Asks `seats` something new, as one ask, replacing what each was asked; the ask's id. More
    /// than one seat makes it a party ask.
    pub(crate) fn ask(&mut self, seats: &[u64], mut asked: Asking) -> u64 {
        // One card for each thing: a thing listed twice (designed and noticed) is offered once.
        let mut things: Vec<String> = Vec::new();
        asked.cards.retain(|card| match &card.thing {
            Some(thing) if things.contains(thing) => false,
            Some(thing) => {
                things.push(thing.clone());
                true
            }
            None => true,
        });
        self.next_ask = self.next_ask.saturating_add(1);
        let id = self.next_ask;
        let ask = SeatAsk {
            id,
            kind: asked.kind,
            prompt: asked.prompt,
            cards: asked.cards,
            note: asked.note,
        };
        for seat in seats {
            // A notice is for the moment before this ask: the new ask replaces it.
            self.notices.remove(seat);
            self.answered.remove(seat);
            self.asks.insert(*seat, ask.clone());
        }
        // A party ask no seat holds any more is forgotten, so the list stays as small as the asks.
        let asks = &self.asks;
        self.parties
            .retain(|party, _| asks.values().any(|open| open.id == *party));
        if seats.len() > 1 {
            self.parties.insert(id, seats.to_vec());
        }
        self.resolving_seat = None;
        #[cfg(feature = "dev-surfaces")]
        if let Some(seat) = seats.first() {
            crate::fixture_host::note(crate::fixture_host::barrier::Barrier::AskSet {
                seat: *seat,
                ask: id,
            });
        }
        id
    }

    /// Asks each seat in `per_seat` with its own tailored prompt/cards under ONE shared party ask
    /// id (`ALPHA-111`, `UI-01`). When any seat answers, `answer_for_party` closes the ask for all
    /// sibling seats so no other seat lingers as `single_asked_seat()`.
    pub(crate) fn ask_party_per_seat(&mut self, per_seat: Vec<(u64, Asking)>) -> u64 {
        self.next_ask = self.next_ask.saturating_add(1);
        let id = self.next_ask;
        let mut seats = Vec::with_capacity(per_seat.len());
        for (seat, mut asked) in per_seat {
            let mut things: Vec<String> = Vec::new();
            asked.cards.retain(|card| match &card.thing {
                Some(thing) if things.contains(thing) => false,
                Some(thing) => {
                    things.push(thing.clone());
                    true
                }
                None => true,
            });
            self.notices.remove(&seat);
            self.answered.remove(&seat);
            self.asks.insert(
                seat,
                SeatAsk {
                    id,
                    kind: asked.kind,
                    prompt: asked.prompt,
                    cards: asked.cards,
                    note: asked.note,
                },
            );
            seats.push(seat);
        }
        let asks = &self.asks;
        self.parties
            .retain(|party, _| asks.values().any(|open| open.id == *party));
        if seats.len() > 1 {
            self.parties.insert(id, seats.clone());
        }
        self.resolving_seat = None;
        #[cfg(feature = "dev-surfaces")]
        if let Some(seat) = seats.first() {
            crate::fixture_host::note(crate::fixture_host::barrier::Barrier::AskSet {
                seat: *seat,
                ask: id,
            });
        }
        id
    }

    /// Whether `seat`'s submitted action is actively resolving on the server (`UI-01`).
    pub(crate) fn is_resolving(&self, seat: u64) -> bool {
        self.resolving_seat == Some(seat)
    }

    /// `seat`'s party ask answered from another seat, until its next ask.
    pub(crate) fn answered_of(&self, seat: u64) -> Option<&Answered> {
        self.answered.get(&seat)
    }

    /// The seat currently holding an open ask when exactly one seat is being asked (a single
    /// player's turn), so waiting seats can name whose turn it is.
    pub(crate) fn single_asked_seat(&self) -> Option<u64> {
        if self.asks.len() == 1 {
            self.asks.keys().next().copied()
        } else {
            None
        }
    }

    /// Forgets what `seat` was asked and the lines it said that no runner took: the seat changed
    /// hands (it left, or another key took it). The answers kept for repeats stay: each is the
    /// key's that did it, so no other key ever meets one, and the key that left can still be told
    /// its Leave (`left_receipt`).
    pub(crate) fn forget_seat(&mut self, seat: u64) {
        self.asks.remove(&seat);
        self.answered.remove(&seat);
        self.inboxes.remove(&seat);
        self.notices.remove(&seat);
        self.rolls.remove(&seat);
        self.stt_on.remove(&seat);
        let asks = &self.asks;
        self.parties
            .retain(|party, _| asks.values().any(|open| open.id == *party));
        if self.resolving_seat == Some(seat) {
            self.resolving_seat = None;
        }
    }

    /// Notes that the roll `roll_id` was called for `seat`'s hero: the shared screen's card of that
    /// roll is the seat's last roll.
    pub(crate) fn roll_called(&mut self, seat: u64, roll_id: &str) {
        if self.rolls.get(&seat).is_none_or(|(id, _)| id != roll_id) {
            self.rolls.insert(seat, (roll_id.to_owned(), None));
        }
    }

    /// `seat`'s last roll as the shared screen showed it: the card `shown` when it is the seat's
    /// called roll (kept from then on), else the one kept.
    pub(crate) fn last_roll(&mut self, seat: u64, shown: Option<&RollView>) -> Option<RollView> {
        let (id, kept) = self.rolls.get_mut(&seat)?;
        if let Some(shown) = shown.filter(|shown| shown.id == *id) {
            *kept = Some(shown.clone());
        }
        kept.clone()
    }

    /// Gives `seat` a word from the table, in place of the one it had, until the next ask.
    pub(crate) fn note(&mut self, seat: u64, text: &str) {
        self.notices.insert(seat, text.to_owned());
        #[cfg(feature = "dev-surfaces")]
        crate::fixture_host::note(crate::fixture_host::barrier::Barrier::Notice {
            seat,
            text: text.to_owned(),
        });
    }

    /// The word from the table `seat` shows now, if any.
    pub(crate) fn notice_of(&self, seat: u64) -> Option<String> {
        self.notices.get(&seat).cloned()
    }

    /// Turns talking by voice on or off for `seat`.
    pub(crate) fn set_stt(&mut self, seat: u64, on: bool) {
        if on {
            self.stt_on.insert(seat);
        } else {
            self.stt_on.remove(&seat);
        }
    }

    /// Whether `seat` talks by voice now.
    pub(crate) fn stt_on(&self, seat: u64) -> bool {
        self.stt_on.contains(&seat)
    }

    /// The player of `seat` left the game: what the seat was asked and the lines it said that no
    /// runner took are dropped, so nothing waits on an answer that will not come, and a `Left`
    /// entry is put in its inbox for the runner (the first thing it takes from the seat). `notice`
    /// is the word its phone shows.
    pub(crate) fn leave(&mut self, seat: u64, notice: &str, at_ms: u64) {
        self.asks.remove(&seat);
        self.answered.remove(&seat);
        self.inboxes.remove(&seat);
        let asks = &self.asks;
        self.parties
            .retain(|party, _| asks.values().any(|open| open.id == *party));
        if self.resolving_seat == Some(seat) {
            self.resolving_seat = None;
        }
        self.notices.insert(seat, notice.to_owned());
        self.put_in_inbox(seat, InboxEntry::Left { at_ms });
    }

    /// Host AFK-skip: clears `seat`'s pending ask and, if one was open, delivers a pass line to
    /// `seat`'s inbox so a waiting runner advances immediately instead of stalling until
    /// `LEAVE_AFTER`. Returns whether an ask was cleared.
    pub(crate) fn skip_seat(&mut self, seat: u64, at_ms: u64) -> bool {
        let removed = self.asks.remove(&seat);
        let asks = &self.asks;
        self.parties
            .retain(|party, _| asks.values().any(|open| open.id == *party));
        if self.resolving_seat == Some(seat) {
            self.resolving_seat = None;
        }
        self.notices
            .insert(seat, "Turn skipped by the host.".to_owned());
        if let Some(ask) = removed {
            self.put_in_inbox(
                seat,
                InboxEntry::Line(InboxLine {
                    ask: Some(ask.id),
                    kind: SayKind::Answer,
                    thing: None,
                    text: "Steps back and lets the party take the lead.".to_owned(),
                    to: None,
                    travel_place_id: None,
                    at_ms,
                }),
            );
            true
        } else {
            false
        }
    }

    #[cfg(feature = "dev-surfaces")]
    /// Stops asking `seat`; whether it was asked something.
    pub(crate) fn clear_ask(&mut self, seat: u64) -> bool {
        self.asks.remove(&seat).is_some()
    }

    pub(crate) fn ask_of(&self, seat: u64) -> Option<&SeatAsk> {
        self.asks.get(&seat)
    }

    /// Starts `seat`'s `action` sent by `holder`, in one step with the look for a repeat, so two
    /// copies of one action never both run: `Before` with what it came to when it was done (or
    /// `said_changed` when its id came with another body), `in_flight` while a copy is being done,
    /// else `Started`, after which `finish` must follow.
    pub(crate) fn begin(&mut self, seat: u64, holder: &KeyHash, action: &SeatAction) -> Begun {
        if let Some(before) = self.done_before(seat, holder, action) {
            return Begun::Before(before);
        }
        let said = action.said();
        if !self.doing.entry(seat).or_default().insert(said) {
            return Begun::Before(Err(SeatError::InFlight { said }));
        }
        Begun::Started
    }

    /// `seat`'s action with the phone's id `said` is no longer being done (done, refused or
    /// stopped).
    pub(crate) fn finish(&mut self, seat: u64, said: u64) {
        if let Some(doing) = self.doing.get_mut(&seat) {
            doing.remove(&said);
            if doing.is_empty() {
                self.doing.remove(&seat);
            }
        }
    }

    /// What `holder`'s action at `seat` with `action`'s id came to, when one was taken: the same
    /// outcome for a repeat, or a refusal when the same id came with another body.
    fn done_before(
        &self,
        seat: u64,
        holder: &KeyHash,
        action: &SeatAction,
    ) -> Option<Result<SeatOutcome, SeatError>> {
        let before = self
            .said
            .get(&seat)?
            .iter()
            .find(|before| before.holder == *holder && before.action.said() == action.said())?;
        Some(repeat_of(before, action))
    }

    /// What `holder`'s lobby Leave with `action`'s id came to, and the seat it left, when the key
    /// left the table with it: the book no longer seats the key, and this is how its phone is
    /// still told the Leave was done when the first answer was withheld or lost on the way.
    pub(crate) fn left_receipt(
        &self,
        holder: &KeyHash,
        action: &SeatAction,
    ) -> Option<(u64, Result<SeatOutcome, SeatError>)> {
        self.said.iter().find_map(|(seat, taken)| {
            taken
                .iter()
                .find(|before| {
                    before.holder == *holder
                        && before.action.said() == action.said()
                        && before.outcome
                            == (SeatOutcome::Lobby {
                                lobby: SeatIntentReply::Left,
                            })
                })
                .map(|before| (*seat, repeat_of(before, action)))
        })
    }

    /// Keeps what `holder`'s `action` at `seat` came to, so a repeat of it is answered as before
    /// (the oldest forgotten first when the seat's list is full).
    pub(crate) fn remember(
        &mut self,
        seat: u64,
        holder: &KeyHash,
        action: SeatAction,
        outcome: SeatOutcome,
    ) {
        let taken = self.said.entry(seat).or_default();
        if taken.len() >= MAXIMUM_SAID_IDS {
            taken.pop_front();
        }
        taken.push_back(Receipt {
            holder: holder.clone(),
            action,
            outcome,
        });
    }

    /// Takes `line` as `seat`'s, which waits in the seat's inbox (the oldest forgotten first when
    /// it is full). An answer ends what the seat is asked and gives the answered ask's id; talk
    /// leaves the ask open and gives none. A thing must be one a card of the open ask is about,
    /// and only an answer names one.
    pub(crate) fn say(
        &mut self,
        seat: u64,
        line: Line,
        at_ms: u64,
    ) -> Result<Option<u64>, SeatError> {
        self.say_with_travel_place(seat, line, None, at_ms)
    }

    pub(crate) fn say_with_travel_place(
        &mut self,
        seat: u64,
        line: Line,
        travel_place_id: Option<String>,
        at_ms: u64,
    ) -> Result<Option<u64>, SeatError> {
        let Line {
            text,
            to,
            kind,
            thing,
            ask: answering,
        } = line;
        // An answer to an ask that was replaced (a stale card) is not the new ask's answer.
        if kind == SayKind::Answer
            && let Some(answering) = answering
            && self.asks.get(&seat).is_none_or(|open| open.id != answering)
        {
            return Err(SeatError::StaleAsk { ask: answering });
        }
        let text = text.trim();
        if text.is_empty() {
            return Err(SeatError::EmptyLine);
        }
        if let Some(thing) = &thing {
            let offered = kind == SayKind::Answer
                && self.asks.get(&seat).is_some_and(|ask| {
                    ask.cards
                        .iter()
                        .any(|card| card.thing.as_ref() == Some(thing))
                });
            if !offered {
                return Err(SeatError::UnknownThing {
                    thing: thing.clone(),
                });
            }
        }
        let ask = match kind {
            SayKind::Answer => Some(self.asks.remove(&seat).ok_or(SeatError::NothingAsked)?.id),
            SayKind::Talk => None,
        };
        if let Some(id) = ask {
            self.answer_for_party(seat, id, text);
            self.resolving_seat = Some(seat);
        }
        self.put_in_inbox(
            seat,
            InboxEntry::Line(InboxLine {
                ask,
                kind,
                thing,
                text: text.to_owned(),
                to,
                travel_place_id,
                at_ms,
            }),
        );
        Ok(ask)
    }

    /// Puts the spell `note` `seat`'s hero cast in the seat's inbox, for the runner.
    pub(crate) fn cast(&mut self, seat: u64, note: CastNote, at_ms: u64) {
        self.put_in_inbox(seat, InboxEntry::Cast { note, at_ms });
    }

    /// Whether `seat`'s inbox can take another entry without forgetting the oldest.
    pub(crate) fn inbox_has_room(&self, seat: u64) -> bool {
        self.inboxes
            .get(&seat)
            .is_none_or(|inbox| inbox.len() < MAXIMUM_INBOX_LINES)
    }

    /// Puts `entry` last in `seat`'s inbox, the oldest forgotten first when it is full.
    fn put_in_inbox(&mut self, seat: u64, entry: InboxEntry) {
        let inbox = self.inboxes.entry(seat).or_default();
        if inbox.len() >= MAXIMUM_INBOX_LINES {
            inbox.pop_front();
        }
        inbox.push_back(entry);
    }

    /// The party ask `id` answered from `seat` with `said`: it ends on every other seat it went to,
    /// and each is told who answered.
    fn answer_for_party(&mut self, seat: u64, id: u64, said: &str) {
        let Some(party) = self.parties.remove(&id) else {
            return;
        };
        for other in party.into_iter().filter(|other| *other != seat) {
            if self.asks.get(&other).is_some_and(|open| open.id == id) {
                self.asks.remove(&other);
                self.answered.insert(
                    other,
                    Answered {
                        ask: id,
                        seat,
                        said: said.to_owned(),
                    },
                );
            }
        }
    }

    /// How many Talk lines of `seat` wait in its inbox, not yet taken.
    pub(crate) fn talk_waiting(&self, seat: u64) -> u32 {
        let waiting = self.inboxes.get(&seat).map_or(0, |inbox| {
            inbox.iter().filter(|entry| entry.is_talk()).count()
        });
        u32::try_from(waiting).unwrap_or(u32::MAX)
    }

    /// Drops the Talk lines of `seat` no one took (its day ended); how many.
    pub(crate) fn drop_talk(&mut self, seat: u64) -> u32 {
        let dropped = self.talk_waiting(seat);
        if let Some(inbox) = self.inboxes.get_mut(&seat) {
            inbox.retain(|entry| !entry.is_talk());
        }
        dropped
    }

    /// The oldest entry waiting in the inboxes of `seats` (the earlier seat of the list first when
    /// two were taken at once), taken out of it, with its seat.
    pub(crate) fn take_line(&mut self, seats: &[u64]) -> Option<(u64, InboxEntry)> {
        let seat = seats
            .iter()
            .filter_map(|seat| {
                let entry = self.inboxes.get(seat)?.front()?;
                Some((entry.at_ms(), *seat))
            })
            .min_by_key(|(at_ms, _)| *at_ms)
            .map(|(_, seat)| seat)?;
        let line = self.inboxes.get_mut(&seat)?.pop_front()?;
        #[cfg(feature = "dev-surfaces")]
        if let InboxEntry::Line(taken) = &line {
            crate::fixture_host::note(crate::fixture_host::barrier::Barrier::LineTaken {
                seat,
                ask: taken.ask,
            });
        }
        Some((seat, line))
    }

    /// Notes a line the table heard; the oldest are forgotten first.
    pub(crate) fn hear(&mut self, speaker: Option<&str>, text: &str) {
        self.push_heard(speaker, text, None);
    }

    /// Notes a private line (e.g., *Message* spell or whispered exchange) delivered ONLY to
    /// `seat`'s phone (`V-PRIV01`).
    pub(crate) fn hear_private(&mut self, seat: u64, speaker: Option<&str>, text: &str) {
        self.push_heard(speaker, text, Some(seat));
    }

    fn push_heard(&mut self, speaker: Option<&str>, text: &str, seat_only: Option<u64>) {
        if self.heard.len() >= MAXIMUM_STORY_LINES {
            self.heard.pop_front();
        }
        self.next_heard = self.next_heard.saturating_add(1);
        self.heard.push_back(Heard {
            id: self.next_heard,
            speaker: speaker.map(str::to_owned),
            text: text.to_owned(),
            seat_only,
        });
    }

    /// A new adventure starts for `seats`: the lines the table heard in the last one and the
    /// word each of those seats was left with are forgotten, so their Story pages start clean
    /// (the lines' ids keep counting, so a phone never takes a new line for an old one). How
    /// many lines were forgotten.
    pub(crate) fn start_story_clean(&mut self, seats: &[u64]) -> usize {
        let forgotten = self.heard.len();
        self.heard.clear();
        for seat in seats {
            self.notices.remove(seat);
            self.asks.remove(seat);
        }
        let asks = &self.asks;
        self.parties
            .retain(|party, _| asks.values().any(|open| open.id == *party));
        self.resolving_seat = None;
        forgotten
    }

    /// A snapshot of the public lines heard, oldest first, for saving an adventure in progress.
    pub(crate) fn snapshot_heard(&self) -> Vec<SavedLine> {
        self.heard
            .iter()
            .filter(|heard| heard.seat_only.is_none())
            .map(|heard| SavedLine {
                speaker: heard.speaker.clone(),
                text: heard.text.clone(),
            })
            .collect()
    }

    /// Replaces the lines heard with `lines` from a saved adventure and clears `seats`' notices,
    /// keeping line ids monotonically increasing so phones render the restored history cleanly.
    pub(crate) fn restore_heard(&mut self, seats: &[u64], lines: &[SavedLine]) -> usize {
        self.heard.clear();
        for seat in seats {
            self.notices.remove(seat);
            self.asks.remove(seat);
        }
        let asks = &self.asks;
        self.parties
            .retain(|party, _| asks.values().any(|open| open.id == *party));
        self.resolving_seat = None;
        let keep = lines.len().min(MAXIMUM_STORY_LINES);
        let start = lines.len() - keep;
        for line in &lines[start..] {
            self.hear(line.speaker.as_deref(), &line.text);
        }
        keep
    }

    /// The public lines heard, oldest first, as the seat whose character is `persona` reads them.
    pub(crate) fn story_lines(&self, persona: &str) -> Vec<StoryLine> {
        self.story_lines_for_seat(None, persona)
    }

    /// The lines heard, oldest first, visible to `seat` (all public lines plus any private lines
    /// scoped to `seat`; `V-PRIV01`).
    pub(crate) fn story_lines_for_seat(&self, seat: Option<u64>, persona: &str) -> Vec<StoryLine> {
        self.heard
            .iter()
            .filter(|heard| {
                heard.seat_only.is_none() || (seat.is_some() && heard.seat_only == seat)
            })
            .map(|heard| StoryLine {
                id: heard.id,
                you: heard.speaker.as_deref() == Some(persona),
                speaker: heard.speaker.clone(),
                text: heard.text.clone(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::SeatTalk;

    /// Live run 4b: the last story's closing word stood on the phone's Story page into the next
    /// adventure.
    #[test]
    fn a_new_adventure_forgets_the_lines_heard_and_its_seats_notices() {
        let mut talk = SeatTalk::default();
        talk.hear(None, "The bell is gone from its tower.");
        talk.hear(Some("hero-3"), "I look around.");
        talk.note(1, "The story has come to its end.");
        talk.note(2, "A word for another seat.");

        assert_eq!(talk.start_story_clean(&[1]), 2);

        assert!(talk.story_lines("hero-3").is_empty());
        assert_eq!(talk.notice_of(1), None);
        assert_eq!(
            talk.notice_of(2).as_deref(),
            Some("A word for another seat.")
        );
        // A line of the new adventure is never taken for one of the last.
        talk.hear(None, "A ledger lies under the cliff.");
        assert_eq!(talk.story_lines("hero-3")[0].id, 3);
    }
}
