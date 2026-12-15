//! The dice tray's moments: when each roll the host sends plays, and how its time is spent (the
//! tray's arrival, the throw at the server's pace, the held breath of the slowed last tumble, the
//! reveal, the count, the stamp, the leaving). Moments never overlap: they wait in a queue, which
//! hurries when rolls pile up behind. Nothing here draws; [`crate::dice_stage`] does.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use df_battle_dice::RapierTumbler;

use crate::animator::{ATTACK_EVENT, DAMAGE_EVENT, TURN_EVENT};
use crate::dice_roll::{NaturalRoll, RollKind, RollOutcome, RollView};
use crate::wire::{BattleView, CombatantView, FeedLine, VfxLogEntry, VfxPhase};

/// `BattleView::phase` while the battle runs, and once it is over.
pub const RUNNING_PHASE: &str = "running";
pub const ENDED_PHASE: &str = "ended";

/// How fully a moment plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DicePace {
    /// The whole explained moment: headline, need, chips, slowed last tumble, reveal and stamp.
    Full,
    /// An attack or save followed by damage. End the d20 shot on reveal.
    Hit,
    /// Start the damage throw on that same beat and carry the verdict through it.
    DamageAfterHit {
        seq: u64,
        outcome: RollOutcome,
        total: i64,
        kept_d20: Option<u32>,
        other_d20: Option<u32>,
    },
    /// One spell damage roll after all defenders make their saves together.
    AreaDamage,
    /// A short moment: the dice at full speed, the total and no held breath (damage).
    Quick,
    /// Consecutive automatic damage packets, such as the darts of Magic Missile.
    Volley { last: bool },
    /// Dice only, a name tag and total under each die (initiative).
    Compact,
}

impl DicePace {
    fn linked_damage(self) -> bool {
        matches!(self, Self::DamageAfterHit { .. } | Self::AreaDamage)
    }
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

/// Pair consecutive rolls, even when a non-roll event (e.g. a feature)
/// separates their feed numbers. Never pair different targets. A miss may still deal real
/// damage (Potent Cantrip).
pub fn pace_in(rolls: &[RollView], index: usize) -> DicePace {
    let roll = &rolls[index];
    if let Some(cast) = roll.area_cast {
        return if roll.kind == RollKind::Damage {
            DicePace::AreaDamage
        } else if rolls[index + 1..]
            .iter()
            .take_while(|r| r.area_cast == Some(cast))
            .any(|r| r.kind == RollKind::Damage)
        {
            DicePace::Hit
        } else {
            DicePace::Full
        };
    }
    let pair = |a: &RollView, b: &RollView| {
        if a.area_cast.is_some()
            || b.area_cast.is_some()
            || b.kind != RollKind::Damage
            || a.seq >= b.seq
            || b.target.is_none()
        {
            return false;
        }
        match a.kind {
            RollKind::Attack => {
                a.roller.is_some()
                    && a.roller == b.roller
                    && a.target == b.target
                    && (matches!(a.outcome, Some(RollOutcome::Hit | RollOutcome::CriticalHit))
                        || (a.outcome == Some(RollOutcome::Miss)
                            && b.health.is_some()
                            && b.total > 0))
            }
            RollKind::SavingThrow => {
                a.roller == b.target
                    && matches!(a.outcome, Some(RollOutcome::Failed | RollOutcome::Saved))
            }
            _ => false,
        }
    };
    let same_packet = |other: &RollView| {
        other.area_cast.is_none()
            && other.kind == RollKind::Damage
            && other.roller == roll.roller
            && other.target == roll.target
            && other.seq.abs_diff(roll.seq) == 1
    };
    if rolls.get(index + 1).is_some_and(|next| pair(roll, next)) {
        DicePace::Hit
    } else if index > 0 && pair(&rolls[index - 1], roll) {
        let attack = &rolls[index - 1];
        DicePace::DamageAfterHit {
            seq: attack.seq,
            // The d20 disappears on its reveal frame. Preserve the rules'
            // choice even for disadvantage, ties and interrupted playback.
            kept_d20: attack
                .dice
                .iter()
                .find(|d| d.sides == 20 && d.kept)
                .map(|d| d.value),
            other_d20: attack
                .dice
                .iter()
                .find(|d| d.sides == 20 && !d.kept)
                .map(|d| d.value),
            outcome: attack.outcome.expect("paired hit"),
            total: attack.total,
        }
    } else if roll.kind == RollKind::Damage
        && roll.roller.is_some()
        && roll.target.is_some()
        && (rolls.get(index + 1).is_some_and(same_packet)
            || (index > 0 && same_packet(&rolls[index - 1])))
    {
        DicePace::Volley {
            last: !rolls.get(index + 1).is_some_and(same_packet),
        }
    } else {
        pace_of(roll.kind)
    }
}

/// When the parts of a moment happen, in milliseconds from its start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MomentTimes {
    /// The dice leave the hand.
    pub throw_ms: f32,
    /// Track milliseconds per millisecond of playback before the slow tail.
    track_rate: f32,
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

/// Longest damage throw between the attack result and contact.
pub const DAMAGE_THROW_MS: f32 = 215.;

/// The parts of a moment's time at `pace`, for a throw whose last die rests `settle_ms` after it
/// leaves the hand. Each part lasts long enough to read across a room (owner rule, AGENTS.md
/// "Scene and interaction timing").
pub fn moment_times(pace: DicePace, settle_ms: u32) -> MomentTimes {
    if pace == DicePace::Hit {
        // The damage throw overlaps the flight. Never wait for a projectile to land.
        let mut times = moment_times(DicePace::Full, settle_ms);
        times.counted_ms = times.reveal_ms;
        times.stamp_ms = times.reveal_ms;
        times.leave_ms = times.reveal_ms;
        times.end_ms = times.leave_ms;
        return times;
    }
    let settle_ms = settle_ms as f32;
    if matches!(
        pace,
        DicePace::DamageAfterHit { .. } | DicePace::AreaDamage | DicePace::Volley { .. }
    ) {
        // Play the original, complete physics track in a short burst.
        // Leave the time for reading *after* the damage is on screen.
        let reveal_ms = settle_ms.min(DAMAGE_THROW_MS);
        let hold = if pace == (DicePace::Volley { last: false }) {
            170.
        } else if pace == DicePace::AreaDamage {
            2400.
        } else {
            1130.
        };
        return MomentTimes {
            throw_ms: 0.,
            track_rate: (settle_ms / reveal_ms.max(1.)).max(1.),
            slowed_from_track_ms: settle_ms,
            reveal_ms,
            counted_ms: reveal_ms,
            stamp_ms: reveal_ms,
            leave_ms: reveal_ms + hold,
            end_ms: reveal_ms + hold + if hold < 200. { 0. } else { 230. },
        };
    }
    let (arrive_ms, slowed, slam_ms, count_ms, stamp_gap_ms, hold_ms, leave_ms) = match pace {
        DicePace::Hit
        | DicePace::DamageAfterHit { .. }
        | DicePace::AreaDamage
        | DicePace::Volley { .. } => unreachable!(),
        DicePace::Full => (380.0, true, 320.0, 520.0, 60.0, 950.0, 320.0),
        DicePace::Quick => (220.0, false, 260.0, 360.0, 0.0, 1050.0, 260.0),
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
        track_rate: 1.,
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
        if self.track_rate != 1. && elapsed_ms >= self.reveal_ms {
            return self.slowed_from_track_ms;
        }
        let thrown_ms = (elapsed_ms - self.throw_ms).max(0.0) * self.track_rate;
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiceCue {
    Throw,
    Breath,
    Reveal,
    Critical,
    Fumble,
}

/// A die that has come to rest, for whoever animates results onward (the opening's turn order).
#[derive(Debug, Clone, PartialEq)]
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
#[derive(Debug, Clone, PartialEq)]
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
    /// Only the settling time changes. The throw starts at the deciding d20 reveal.
    damage_impacts: BTreeMap<u64, f64>,
    /// When the deciding roll may start after movement or a defence.
    melee_starts: BTreeMap<u64, f64>,
    /// The newest roll taken from the host's views.
    offered_seq: u64,
    settled: Vec<DiceSettled>,
    cues: Vec<(u64, DiceCue)>,
    log: Vec<VfxLogEntry>,
}

impl DiceQueue {
    /// Queues `roll` to play at `pace` after the moments before it.
    pub fn enqueue(&mut self, mut roll: RollView, pace: DicePace, now_ms: f64) {
        if let Some(failed) = tumble(&mut roll) {
            self.log
                .push(entry(&roll, failed, VfxPhase::End, now_ms, 0.0));
        }
        self.damage_impacts
            .retain(|seq, _| self.waiting.iter().any(|(r, _)| r.seq == *seq));
        self.melee_starts
            .retain(|seq, _| self.waiting.iter().any(|(r, _)| r.seq == *seq));
        self.waiting.push_back((roll, pace));
        // A linked d20 and its immediate damage share one backlog slot.
        while self.waiting.len() > MOST_WAITING
            && (self.waiting.len() > 2 * MOST_WAITING
                || self
                    .waiting
                    .iter()
                    .filter(|(_, pace)| !pace.linked_damage())
                    .count()
                    > MOST_WAITING)
        {
            if self
                .waiting
                .front()
                .is_some_and(|(_, pace)| *pace == DicePace::Hit)
                && self
                    .waiting
                    .get(1)
                    .is_some_and(|(_, pace)| pace.linked_damage())
                && let Some((dropped, _)) = self.waiting.pop_front()
            {
                self.log
                    .push(entry(&dropped, "skipped", VfxPhase::End, now_ms, 0.));
            }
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
        for (i, roll) in rolls.iter().enumerate() {
            if roll.seq <= self.offered_seq || (roll.area_cast.is_some() && roll.moment_ms == 0) {
                continue;
            }
            let mut shown = roll.clone();
            if shown.area_cast.is_some() {
                // An individual verdict, gauge or health bar would describe just the
                // first defender. The host supplies one result per defender instead.
                shown.outcome = None;
                shown.natural = None;
                shown.need = None;
                shown.margin = None;
                shown.health = None;
                shown.mode = crate::dice_roll::RollMode::Normal;
            }
            self.enqueue(shown, pace_in(rolls, i), now_ms);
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

    /// Whether `rolls` count from lower than the rolls already taken: the battle began again or
    /// was moved back (a replay seek).
    pub fn is_behind(&self, rolls: &[RollView]) -> bool {
        rolls.iter().map(|roll| roll.seq).max().unwrap_or(0) < self.offered_seq
    }

    /// Drops every moment waiting and the one playing, and forgets the rolls taken: the battle
    /// began again or was moved, and no earlier roll plays again.
    pub fn restart(&mut self, now_ms: f64) {
        self.damage_impacts.clear();
        self.melee_starts.clear();
        if let Some(playing) = self.playing.take() {
            let elapsed_ms = playing.elapsed_ms(now_ms);
            self.log.push(entry(
                &playing.roll,
                "skipped",
                VfxPhase::End,
                now_ms,
                elapsed_ms,
            ));
        }
        for (dropped, _) in self.waiting.drain(..) {
            self.log
                .push(entry(&dropped, "skipped", VfxPhase::End, now_ms, 0.0));
        }
        self.offered_seq = 0;
    }

    /// Drops the moments of rolls of `kind` before feed event `before_seq`, waiting or playing
    /// (logged `skipped`): throws whose moment has passed, such as the opening's initiative once a
    /// turn is under way. A kind held ([`Self::hold_kind`]) is kept: the opening holds its
    /// initiative throw for its own beat, though the first turn starts in the same read.
    pub fn skip_before(&mut self, kind: RollKind, before_seq: u64, now_ms: f64) {
        if self.held.contains(&kind) {
            return;
        }
        let passed = |roll: &RollView| roll.kind == kind && roll.seq < before_seq;
        if let Some(playing) = self.playing.take_if(|playing| passed(&playing.roll)) {
            let elapsed_ms = playing.elapsed_ms(now_ms);
            self.log.push(entry(
                &playing.roll,
                "skipped",
                VfxPhase::End,
                now_ms,
                elapsed_ms,
            ));
        }
        let (dropped, kept): (Vec<_>, Vec<_>) =
            self.waiting.drain(..).partition(|(roll, _)| passed(roll));
        self.waiting = kept.into();
        for (roll, _) in dropped {
            self.log
                .push(entry(&roll, "skipped", VfxPhase::End, now_ms, 0.0));
        }
    }

    /// One die per recorded dart. The first die rolls through the flight,
    /// followed by short throws at the remaining impacts.
    pub fn land_volley(&mut self, seq: u64, target: &str, times: impl Iterator<Item = f64>) {
        let mut rolls = self.waiting.iter().skip_while(|(r, _)| r.seq <= seq);
        for at in times {
            let Some((r, DicePace::Volley { .. })) = rolls.next() else {
                break;
            };
            if r.target.as_deref() != Some(target) {
                break;
            }
            self.damage_impacts.insert(r.seq, at);
        }
    }

    /// Match the first roll of the cast (area saves follow the cast's feed number).
    pub fn land_damage(&mut self, seq: u64, area: bool, at_ms: f64) {
        let mut rolls = self
            .playing
            .iter()
            .map(|p| (&p.roll, p.pace))
            .chain(self.waiting.iter().map(|(r, p)| (r, *p)));
        let Some((decision, DicePace::Hit)) = rolls.find(|(r, _)| r.seq >= seq) else {
            return;
        };
        if let Some(cast) = decision.area_cast {
            // The burst releases first. Its targets flash together on the strike
            // just afterwards, even for a spell with no projectile flight.
            if cast != seq {
                return;
            }
        } else if decision.seq != seq && !(area && decision.kind == RollKind::SavingThrow) {
            return;
        }
        if let Some((damage, pace)) = rolls.next()
            && pace.linked_damage()
        {
            if pace == DicePace::AreaDamage {
                self.damage_impacts
                    .entry(damage.seq)
                    .and_modify(|at| *at = at.max(at_ms))
                    .or_insert(at_ms);
            } else {
                self.damage_impacts.insert(damage.seq, at_ms);
            }
        }
    }

    /// If the walk runs long, defer the entire pair. The d20 still hands
    /// off directly to the short damage tumble on the exact contact clock.
    pub fn align_melee(&mut self, seq: u64, at: f64) {
        let mut rolls = self.waiting.iter().skip_while(|(r, _)| r.seq != seq);
        if let Some((attack, DicePace::Hit)) = rolls.next()
            && let Some((damage, pace @ DicePace::DamageAfterHit { .. })) = rolls.next()
        {
            let hit = moment_times(DicePace::Hit, attack.settle_ms);
            let roll = moment_times(*pace, damage.settle_ms);
            self.melee_starts
                .insert(seq, at - f64::from(hit.end_ms) - f64::from(roll.reveal_ms));
        }
    }

    fn schedule(&self, roll: &RollView, pace: DicePace, start: f64) -> MomentTimes {
        let mut times = moment_times(pace, roll.settle_ms);
        if let DicePace::Volley { last } = pace
            && let Some(at) = self.damage_impacts.get(&roll.seq)
        {
            let reveal = ((*at - start) as f32).max(85.);
            times.throw_ms = (reveal - 680.).max(0.);
            times.track_rate = roll.settle_ms as f32 / (reveal - times.throw_ms);
            times.reveal_ms = reveal;
            times.counted_ms = reveal;
            times.stamp_ms = reveal;
            times.leave_ms = reveal + if last { 415. } else { 0. };
            times.end_ms = times.leave_ms + if last { 110. } else { 0. };
        }
        if pace.linked_damage()
            && let Some(at) = self.damage_impacts.get(&roll.seq)
        {
            // Stretch the tumble through the flight, keeping the same turn duration.
            // The frame that started the d20 may have missed its forecast
            // by a few milliseconds. Let the damage tumble absorb that
            // difference instead of pinning it to another full 215 ms.
            let minimum = if pace == DicePace::AreaDamage {
                1.
            } else {
                times.reveal_ms.min(85.)
            };
            // A late contact can outlast the usual tray hold. Never reveal
            // health early just to fit that hold, even on an in-flight roll.
            let reveal = ((*at - start) as f32).max(minimum);
            let min_read = if pace == DicePace::AreaDamage {
                2200.
            } else {
                750.
            };
            let extra = (reveal + min_read - times.leave_ms).max(0.);
            times.leave_ms += extra;
            times.end_ms += extra;
            times.track_rate = roll.settle_ms as f32 / reveal.max(1.);
            times.reveal_ms = reveal;
            times.counted_ms = reveal;
            times.stamp_ms = reveal;
        }
        times
    }

    /// When each roll waiting or playing shows its result, by its feed sequence number, oldest
    /// first, if nothing more is queued: the playing moment's own reveal, then each waiting one's
    /// once the moments before it end, at the pace it will start at (`advance`). A moment already
    /// revealed and a held kind are left out.
    pub fn reveals(&self, now_ms: f64) -> Vec<(u64, f64)> {
        let mut reveals = Vec::new();
        let mut free_ms = now_ms;
        if let Some(playing) = &self.playing {
            if !playing.revealed {
                reveals.push((
                    playing.roll.seq,
                    playing.started_ms + f64::from(playing.times.reveal_ms),
                ));
            }
            free_ms = free_ms.max(playing.started_ms + f64::from(playing.times.end_ms));
        }
        let mut started = 0;
        for (roll, pace) in &self.waiting {
            if self.held.contains(&roll.kind) {
                continue;
            }
            started += 1;
            let behind = self.waiting.len() - started;
            let pace = match pace {
                DicePace::Full if behind >= HURRY_BACKLOG => DicePace::Quick,
                pace => *pace,
            };
            if let Some(&start) = self.melee_starts.get(&roll.seq) {
                free_ms = free_ms.max(start);
            }
            let times = self.schedule(roll, pace, free_ms);
            reveals.push((roll.seq, free_ms + f64::from(times.reveal_ms)));
            free_ms += f64::from(times.end_ms);
        }
        reveals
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

    /// Drops the initiative throws from before the turn that began at feed event `turn_seq`:
    /// they have had their moment (a replay stepped on from its start into a turn, a page opened
    /// mid-fight; live, the host's dice hold keeps a turn back until the throws before it are
    /// done). While the host holds the battle's `opening` its throw keeps its moment, held for
    /// the throw beat or playing in it: the rules start the first turn in the read that rolls
    /// initiative.
    pub fn skip_stale_initiative(&mut self, turn_seq: u64, opening: bool, now_ms: f64) {
        if !opening {
            self.skip_before(RollKind::Initiative, turn_seq, now_ms);
        }
    }

    /// Lets go of `kind` and drops its moments, waiting or playing (logged `skipped`): the opening
    /// that held them ended before its throw (skipped, or the host let it go).
    pub fn drop_kind(&mut self, kind: RollKind, now_ms: f64) {
        self.held.remove(&kind);
        self.skip_before(kind, u64::MAX, now_ms);
        self.advance(now_ms, &|_| None);
    }

    /// Moves time to `now_ms`: reports dice that came to rest (placed by `die_point`, the page
    /// point of die `index` of the playing roll), and starts the next moment when the one playing
    /// ends.
    pub fn advance(&mut self, now_ms: f64, die_point: &dyn Fn(usize) -> Option<[f32; 2]>) {
        self.report_rests(now_ms, die_point);
        let mut next_start = now_ms;
        if let Some(playing) = &self.playing
            && playing.elapsed_ms(now_ms) >= playing.times.end_ms
        {
            if matches!(
                playing.pace,
                DicePace::Hit | DicePace::Volley { last: false }
            ) {
                // Preserve the scheduled reveal through frame quantisation.
                next_start = playing.started_ms + f64::from(playing.times.end_ms);
            }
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
        let seq = self.waiting[index].0.seq;
        if self
            .melee_starts
            .get(&seq)
            .is_some_and(|start| *start > now_ms)
        {
            return;
        }
        self.melee_starts.remove(&seq);
        let Some((roll, pace)) = self.waiting.remove(index) else {
            return;
        };
        let behind = self.waiting.len();
        let pace = match pace {
            DicePace::Full if behind >= HURRY_BACKLOG => DicePace::Quick,
            pace => pace,
        };
        let now_ms = if matches!(
            pace,
            DicePace::DamageAfterHit { .. } | DicePace::AreaDamage | DicePace::Volley { .. }
        ) {
            next_start
        } else {
            now_ms
        };
        let times = self.schedule(&roll, pace, now_ms);
        self.damage_impacts.remove(&roll.seq);
        self.log
            .push(entry(&roll, "tray", VfxPhase::Start, now_ms, times.end_ms));
        if times.throw_ms == 0. {
            self.cues.push((roll.seq, DiceCue::Throw));
        }
        self.playing = Some(Playing {
            settled: vec![false; roll.dice.len()],
            thrown: times.throw_ms == 0.,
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

    pub fn next_waiting(&self) -> Option<&RollView> {
        self.waiting.front().map(|(roll, _)| roll)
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

/// A melee swing can wind up under the attack roll. Time contact to
/// the paired damage die, even with a feature line between the two.
/// A miss or unpaired verdict keeps its own clock.
pub fn melee_reveal(rolls: &[RollView], reveals: &[(u64, f64)], seq: u64) -> Option<f64> {
    let index = rolls
        .iter()
        .position(|roll| roll.seq == seq && roll.kind == RollKind::Attack)?;
    let damage = rolls.get(index + 1)?;
    if !matches!(pace_in(rolls, index + 1), DicePace::DamageAfterHit { .. }) {
        return None;
    }
    reveals
        .iter()
        .find_map(|&(id, at)| (id == damage.seq).then_some(at))
}

/// When the outcome of feed event `seq` may show, among `reveals` (`DiceQueue::reveals`): the
/// reveal of the newest roll at or before it, the roll that decides it; `None` when no roll to
/// come decides it.
pub fn outcome_at(reveals: &[(u64, f64)], seq: u64) -> Option<f64> {
    reveals
        .iter()
        .filter(|(roll, _)| *roll <= seq)
        .max_by_key(|(roll, _)| *roll)
        .map(|(_, at_ms)| *at_ms)
}

/// The attack roll that delivers feature line `index` of `lines` (a Sneak Attack, a Divine
/// Smite): the nearest attack by its actor (at its target, when it names one) in the same turn,
/// after it or before it; `None` for a feature no attack delivers (a Rage, a Second Wind). Its
/// look and sound wait for that attack's die, as the hit does.
pub fn delivering_attack(lines: &[&FeedLine], index: usize) -> Option<usize> {
    let line = lines.get(index)?;
    if line.kind == ATTACK_EVENT || line.cue.as_ref()?.feature.is_none() {
        return None;
    }
    let delivers = |other: &FeedLine| {
        other.kind == ATTACK_EVENT
            && other.actor == line.actor
            && (line.target.is_none() || other.target == line.target)
    };
    // A feature between a hit and its damage belongs to that open
    // attack, even when the next attack has the same actor and target.
    if line.target.is_some()
        && let Some((previous, attack)) = lines[..index]
            .iter()
            .enumerate()
            .rev()
            .take_while(|(_, earlier)| earlier.kind != TURN_EVENT)
            .find(|(_, earlier)| earlier.kind == ATTACK_EVENT || earlier.kind == DAMAGE_EVENT)
        && delivers(attack)
    {
        return Some(previous);
    }
    let after = lines[index + 1..]
        .iter()
        .take_while(|later| later.kind != TURN_EVENT)
        .position(|later| delivers(later))
        .map(|offset| index + 1 + offset);
    after.or_else(|| {
        lines[..index]
            .iter()
            .rev()
            .take_while(|earlier| earlier.kind != TURN_EVENT)
            .position(|earlier| delivers(earlier))
            .map(|offset| index - 1 - offset)
    })
}

/// When the first roll after feed event `seq`, and before event `before_seq` when given, reveals
/// (`reveals`): what decides an action whose roll follows it, such as a spell's attack or save.
pub fn decided_by(reveals: &[(u64, f64)], seq: u64, before_seq: Option<u64>) -> Option<f64> {
    reveals
        .iter()
        .filter(|(roll, _)| *roll > seq && before_seq.is_none_or(|before| *roll < before))
        .min_by_key(|(roll, _)| *roll)
        .map(|(_, at_ms)| *at_ms)
}

/// What the panels may tell of `battle` at `now_ms` while its rolls (`reveals`) are still to
/// land: a feed line shows once the roll deciding it lands, and a combatant's hit points and
/// conditions (down, dead, prone) stay as `told` showed them until the last roll lands.
pub fn told_by(
    battle: &BattleView,
    told: &[CombatantView],
    reveals: &[(u64, f64)],
    now_ms: f64,
) -> BattleView {
    let mut shown = battle.clone();
    shown
        .feed
        .retain(|line| outcome_at(reveals, line.seq).is_none_or(|at_ms| at_ms <= now_ms));
    if last_reveal(reveals).is_some_and(|at_ms| at_ms > now_ms) {
        // Hold turn ownership to the last turn_start line that survived the reveal gate so
        // banner, turn-order rail, and camera never jump ahead of pending attacks or saves.
        if let Some(turn_actor) = shown
            .feed
            .iter()
            .rev()
            .find(|line| line.kind == TURN_EVENT)
            .and_then(|line| line.actor.clone())
        {
            shown.active = Some(turn_actor);
        }
        // Nor does the battle end before the die that ends it lands.
        shown.winner = None;
        if shown.phase == ENDED_PHASE {
            shown.phase = RUNNING_PHASE.to_owned();
        }
        for combatant in &mut shown.combatants {
            if let Some(before) = told.iter().find(|before| before.id == combatant.id) {
                combatant.hit_points = before.hit_points;
                // A volley can land on one defender several times. Preserve the
                // server's individual HP steps while subsequent dice still roll.
                for roll in &battle.dice_rolls {
                    if roll.target.as_deref() == Some(combatant.id.as_str())
                        && let Some(health) = &roll.health
                        && outcome_at(reveals, roll.seq).is_some_and(|t| t <= now_ms)
                    {
                        combatant.hit_points = health.after;
                    }
                }
                combatant.temporary = before.temporary;
                combatant.conditions.clone_from(&before.conditions);
                combatant.death_saves = before.death_saves;
            }
        }
    }
    shown
}

/// When the last of `reveals` shows: everything those rolls decide is known by then.
pub fn last_reveal(reveals: &[(u64, f64)]) -> Option<f64> {
    reveals.iter().map(|(_, at_ms)| *at_ms).reduce(f64::max)
}

/// A tray log entry of `roll`: recipe `dice.<kind>`, `part` what it is about.
/// Tumbles `roll`'s seeded throw (the server sends its seed, not its tracks) once, as the roll is
/// queued, with the page's own physics; a throw sent with its tracks plays as sent. A throw that
/// cannot be tumbled is dropped (the moment plays without dice) and named for the log.
fn tumble(roll: &mut RollView) -> Option<&'static str> {
    let throw = roll.throw.as_ref().filter(|throw| throw.needs_tumble())?;
    match throw.materialize_with(&RapierTumbler::new()) {
        Ok(tumbled) => {
            roll.throw = Some(tumbled);
            None
        }
        Err(_) => {
            roll.throw = None;
            for die in &mut roll.dice {
                die.tracks.clear();
            }
            Some("tumble_failed")
        }
    }
}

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
        play_ms: None,
    }
}
