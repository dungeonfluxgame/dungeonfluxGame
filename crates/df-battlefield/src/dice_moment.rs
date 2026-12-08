//! The dice tray's moments: when each roll the host sends plays, and how its time is spent (the
//! tray's arrival, the throw at the server's pace, the held breath of the slowed last tumble, the
//! reveal, the count, the stamp, the leaving). Moments never overlap: they wait in a queue, which
//! hurries when rolls pile up behind. Nothing here draws; [`crate::dice_stage`] does.
use std::collections::{BTreeSet, VecDeque};

use crate::dice_roll::{NaturalRoll, RollKind, RollView};
use crate::wire::{VfxLogEntry, VfxPhase};

/// How fully a moment plays.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DicePace {
    /// The whole explained moment: headline, need, chips, slowed last tumble, reveal and stamp.
    Full,
    /// A short moment: the dice at full speed, the total and no held breath (damage).
    Quick,
    /// Dice only, a name tag and total under each die (initiative).
    Compact,
}

/// The pace each kind of roll plays at when nothing is waiting behind it.
pub fn pace_of(kind: RollKind) -> DicePace {
    match kind {
        RollKind::Attack | RollKind::SavingThrow | RollKind::AbilityCheck | RollKind::DeathSave => {
            DicePace::Full
        }
        RollKind::Damage => DicePace::Quick,
        RollKind::Initiative => DicePace::Compact,
    }
}

/// When the parts of a moment happen, in milliseconds from its start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MomentTimes {
    /// The dice leave the hand.
    pub throw_ms: f32,
    /// The tumble's own time (on the server's track) from which it plays slowed.
    pub slowed_from_track_ms: f32,
    /// The last die rests and its number slams in.
    pub reveal_ms: f32,
    /// The total has counted up with the modifiers.
    pub counted_ms: f32,
    /// The outcome's stamp lands.
    pub stamp_ms: f32,
    /// The tray starts to leave.
    pub leave_ms: f32,
    pub end_ms: f32,
}

/// The slowed last tumble plays at this share of its speed...
const SLOWED_SHARE: f32 = 0.42;
/// ...for this much of the track before rest, in milliseconds of the track.
const SLOWED_TRACK_MS: f32 = 300.0;
/// Rolls waiting behind the current one that make it play one pace quicker...
const HURRY_BACKLOG: usize = 2;
/// ...and that make the oldest waiting moments drop to the feed unplayed.
const MOST_WAITING: usize = 6;
/// At most this many rests and cues wait to be taken; older ones are dropped.
const MOST_UNTAKEN: usize = 64;

/// The parts of a moment's time at `pace`, for a throw whose last die rests `settle_ms` after it
/// leaves the hand. Each part lasts long enough to read across a room (owner rule, AGENTS.md
/// "Scene and interaction timing").
pub fn moment_times(pace: DicePace, settle_ms: u32) -> MomentTimes {
    let settle_ms = settle_ms as f32;
    let (arrive_ms, slowed, slam_ms, count_ms, stamp_gap_ms, hold_ms, leave_ms) = match pace {
        DicePace::Full => (380.0, true, 320.0, 520.0, 60.0, 900.0, 320.0),
        DicePace::Quick => (220.0, false, 260.0, 360.0, 0.0, 700.0, 260.0),
        DicePace::Compact => (220.0, false, 240.0, 0.0, 0.0, 1100.0, 300.0),
    };
    let slowed_from_track_ms = if slowed {
        (settle_ms - SLOWED_TRACK_MS).max(0.0)
    } else {
        settle_ms
    };
    let slowed_ms = (settle_ms - slowed_from_track_ms) / SLOWED_SHARE;
    let reveal_ms = arrive_ms + slowed_from_track_ms + slowed_ms;
    let counted_ms = reveal_ms + slam_ms + count_ms;
    let stamp_ms = counted_ms + stamp_gap_ms;
    let leave_at_ms = stamp_ms + hold_ms;
    MomentTimes {
        throw_ms: arrive_ms,
        slowed_from_track_ms,
        reveal_ms,
        counted_ms,
        stamp_ms,
        leave_ms: leave_at_ms,
        end_ms: leave_at_ms + leave_ms,
    }
}

/// How long a moment of `kind` lasts at its usual pace, in milliseconds (for
/// [`RollView::moment_ms`]).
pub fn moment_ms(kind: RollKind, settle_ms: u32) -> u32 {
    moment_times(pace_of(kind), settle_ms).end_ms.round() as u32
}

impl MomentTimes {
    /// The track's time to show `elapsed_ms` into the moment: still before the throw, real time,
    /// then slowed for the last tumble, then at rest.
    pub fn track_ms(&self, elapsed_ms: f32) -> f32 {
        let thrown_ms = (elapsed_ms - self.throw_ms).max(0.0);
        if thrown_ms <= self.slowed_from_track_ms {
            return thrown_ms;
        }
        self.slowed_from_track_ms + (thrown_ms - self.slowed_from_track_ms) * SLOWED_SHARE
    }

    /// How far into the held breath (the slowed last tumble) `elapsed_ms` is, 0 to 1; 0 outside.
    pub fn breath_share(&self, elapsed_ms: f32) -> f32 {
        let from_ms = self.throw_ms + self.slowed_from_track_ms;
        let span_ms = self.reveal_ms - from_ms;
        if span_ms <= 0.0 || elapsed_ms < from_ms || elapsed_ms > self.reveal_ms {
            return 0.0;
        }
        (elapsed_ms - from_ms) / span_ms
    }
}

/// A beat of a moment that a sound may follow (the audio's hook): the dice leave the hand, the
/// held breath starts, the number slams in, and a natural 20 or 1 is shown.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiceCue {
    Throw,
    Breath,
    Reveal,
    Critical,
    Fumble,
}

/// A die that has come to rest, for whoever animates results onward (the opening's turn order).
#[derive(Clone, Debug, PartialEq)]
pub struct DiceSettled {
    pub seq: u64,
    pub roller: Option<String>,
    pub value: u32,
    pub total: i64,
    /// The die's point on the page at rest, in CSS pixels.
    pub at_css: [f32; 2],
    pub at_ms: f64,
}

/// The moment playing now.
#[derive(Clone, Debug, PartialEq)]
pub struct Playing {
    pub roll: RollView,
    pub pace: DicePace,
    pub times: MomentTimes,
    pub started_ms: f64,
    /// The dice (of [`RollView::dice`]) already reported at rest.
    settled: Vec<bool>,
    thrown: bool,
    breathing: bool,
    revealed: bool,
}

impl Playing {
    pub fn elapsed_ms(&self, now_ms: f64) -> f32 {
        (now_ms - self.started_ms) as f32
    }
}

/// The moments waiting and the one playing.
#[derive(Debug, Default)]
pub struct DiceQueue {
    waiting: VecDeque<(RollView, DicePace)>,
    playing: Option<Playing>,
    held: BTreeSet<RollKind>,
    /// The newest roll taken from the host's views.
    offered_seq: u64,
    settled: Vec<DiceSettled>,
    cues: Vec<(u64, DiceCue)>,
    log: Vec<VfxLogEntry>,
}

impl DiceQueue {
    /// Queues `roll` to play at `pace` after the moments before it.
    pub fn enqueue(&mut self, roll: RollView, pace: DicePace, now_ms: f64) {
        self.waiting.push_back((roll, pace));
        while self.waiting.len() > MOST_WAITING {
            if let Some((dropped, _)) = self.waiting.pop_front() {
                self.log
                    .push(entry(&dropped, "skipped", VfxPhase::End, now_ms, 0.0));
            }
        }
    }

    /// Queues the rolls of a view the queue has not taken yet, each at its kind's pace. A view
    /// whose rolls count from lower again is a restarted battle: what waits is dropped.
    pub fn offer(&mut self, rolls: &[RollView], now_ms: f64) {
        let newest = rolls.iter().map(|roll| roll.seq).max().unwrap_or(0);
        if newest < self.offered_seq {
            self.waiting.clear();
            self.offered_seq = 0;
        }
        for roll in rolls {
            if roll.seq > self.offered_seq {
                self.enqueue(roll.clone(), pace_of(roll.kind), now_ms);
            }
        }
        self.offered_seq = self.offered_seq.max(newest);
    }

    /// Takes a page's first view: the rolls made before the page opened are passed over, except
    /// those `keep` names (the opening's initiative throw), which queue as [`Self::offer`] does.
    pub fn offer_first(
        &mut self,
        rolls: &[RollView],
        keep: &dyn Fn(&RollView) -> bool,
        now_ms: f64,
    ) {
        let kept: Vec<RollView> = rolls.iter().filter(|roll| keep(roll)).cloned().collect();
        self.offer(&kept, now_ms);
        let newest = rolls.iter().map(|roll| roll.seq).max().unwrap_or(0);
        self.offered_seq = self.offered_seq.max(newest);
    }

    /// Keeps moments of `kind` waiting (the opening holds the initiative throw for its cards).
    pub fn hold_kind(&mut self, kind: RollKind) {
        self.held.insert(kind);
    }

    /// Lets moments of `kind` play again.
    pub fn release_kind(&mut self, kind: RollKind, now_ms: f64) {
        self.held.remove(&kind);
        self.advance(now_ms, &|_| None);
    }

    /// Moves time to `now_ms`: reports dice that came to rest (placed by `die_point`, the page
    /// point of die `index` of the playing roll), and starts the next moment when the one playing
    /// ends.
    pub fn advance(&mut self, now_ms: f64, die_point: &dyn Fn(usize) -> Option<[f32; 2]>) {
        self.report_rests(now_ms, die_point);
        if let Some(playing) = &self.playing
            && playing.elapsed_ms(now_ms) >= playing.times.end_ms
        {
            self.log.push(entry(
                &playing.roll,
                "tray",
                VfxPhase::End,
                now_ms,
                playing.elapsed_ms(now_ms),
            ));
            self.playing = None;
        }
        if self.playing.is_some() {
            return;
        }
        let Some(index) = self
            .waiting
            .iter()
            .position(|(roll, _)| !self.held.contains(&roll.kind))
        else {
            return;
        };
        let Some((roll, pace)) = self.waiting.remove(index) else {
            return;
        };
        let behind = self.waiting.len();
        let pace = match pace {
            DicePace::Full if behind >= HURRY_BACKLOG => DicePace::Quick,
            pace => pace,
        };
        let times = moment_times(pace, roll.settle_ms);
        self.log
            .push(entry(&roll, "tray", VfxPhase::Start, now_ms, times.end_ms));
        self.playing = Some(Playing {
            settled: vec![false; roll.dice.len()],
            thrown: false,
            breathing: false,
            revealed: false,
            roll,
            pace,
            times,
            started_ms: now_ms,
        });
    }

    fn report_rests(&mut self, now_ms: f64, die_point: &dyn Fn(usize) -> Option<[f32; 2]>) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let elapsed_ms = playing.elapsed_ms(now_ms);
        let track_ms = playing.times.track_ms(elapsed_ms);
        for (index, die) in playing.roll.dice.iter().enumerate() {
            if playing.settled[index] {
                continue;
            }
            let rests_ms = die
                .tracks
                .iter()
                .filter_map(|track| playing.roll.throw.as_ref()?.dice.get(*track))
                .map(|track| track.settle_ms())
                .fold(0.0, f32::max);
            if track_ms < rests_ms || elapsed_ms < playing.times.throw_ms {
                continue;
            }
            playing.settled[index] = true;
            self.log.push(entry(
                &playing.roll,
                &format!("d{}", die.sides),
                VfxPhase::Settle,
                now_ms,
                elapsed_ms - playing.times.throw_ms,
            ));
            self.settled.push(DiceSettled {
                seq: playing.roll.seq,
                roller: die.roller.clone().or_else(|| playing.roll.roller.clone()),
                value: die.value,
                total: die.total.unwrap_or(playing.roll.total),
                at_css: die_point(index).unwrap_or([0.0, 0.0]),
                at_ms: now_ms,
            });
        }
        let seq = playing.roll.seq;
        if !playing.thrown && elapsed_ms >= playing.times.throw_ms {
            playing.thrown = true;
            self.cues.push((seq, DiceCue::Throw));
        }
        if !playing.breathing && playing.times.breath_share(elapsed_ms) > 0.0 {
            playing.breathing = true;
            self.cues.push((seq, DiceCue::Breath));
        }
        if !playing.revealed && elapsed_ms >= playing.times.reveal_ms {
            playing.revealed = true;
            self.cues.push((seq, DiceCue::Reveal));
            match playing.roll.natural {
                Some(NaturalRoll::Twenty) => self.cues.push((seq, DiceCue::Critical)),
                Some(NaturalRoll::One) => self.cues.push((seq, DiceCue::Fumble)),
                None => {}
            }
            self.log.push(entry(
                &playing.roll,
                "tray",
                VfxPhase::Reveal,
                now_ms,
                elapsed_ms,
            ));
        }
        let extra = self.settled.len().saturating_sub(MOST_UNTAKEN);
        self.settled.drain(..extra);
        let extra = self.cues.len().saturating_sub(MOST_UNTAKEN);
        self.cues.drain(..extra);
    }

    pub fn playing(&self) -> Option<&Playing> {
        self.playing.as_ref()
    }

    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// The dice that came to rest since the last call.
    pub fn take_settled(&mut self) -> Vec<DiceSettled> {
        std::mem::take(&mut self.settled)
    }

    /// The sound cues since the last call, with their roll's feed sequence number.
    pub fn take_cues(&mut self) -> Vec<(u64, DiceCue)> {
        std::mem::take(&mut self.cues)
    }

    /// The tray's start, settle, reveal and end lines since the last call, for the effect log.
    pub fn take_log(&mut self) -> Vec<VfxLogEntry> {
        std::mem::take(&mut self.log)
    }
}

/// A tray log entry of `roll`: recipe `dice.<kind>`, `part` what it is about.
fn entry(
    roll: &RollView,
    part: &str,
    phase: VfxPhase,
    at_ms: f64,
    duration_ms: f32,
) -> VfxLogEntry {
    VfxLogEntry {
        seq: roll.seq,
        recipe: format!("dice.{}", roll.kind.key()),
        part: part.to_owned(),
        phase,
        at_ms,
        duration_ms: f64::from(duration_ms),
        hit: roll
            .outcome
            .filter(|_| roll.kind == RollKind::Attack)
            .map(|outcome| outcome.favours_roller()),
    }
}
