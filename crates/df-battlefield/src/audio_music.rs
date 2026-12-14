//! Following the music the host's tempo engine directs (`wire::MusicView`), kept free of the page
//! so it is tested natively: a cue plays from where the host says it is, so a reconnected page
//! joins in time; the same cue keeps playing across reads; a new cue crossfades in; a new epoch
//! (a restart, a seek, a loaded replay) drops the old cue and stingers; each stinger plays once,
//! unless it is too old to land with what it marks. The DM's lines are followed the same way:
//! each is heard at most once. The page plays what this says and decides nothing else.
use std::collections::BTreeSet;

use crate::wire::MusicView;

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod percussion;

/// A stinger older than this when the page reads it is skipped, in milliseconds.
pub const STALE_STINGER_MS: u64 = 1_500;
/// The most stingers of one epoch remembered as played.
const MOST_STINGERS: usize = 256;

/// What the music bus should do now.
#[derive(Debug, Clone, PartialEq)]
pub enum MusicAction {
    /// Crossfade to `track` from `position_ms` into it (before wrapping at the loop or the file's
    /// end).
    Start {
        track: String,
        address: String,
        position_ms: u64,
        /// The loop's length; 0 is the file's length.
        loop_ms: u32,
        looping: bool,
        crossfade_ms: u32,
        gain: f32,
        /// The feed event it waits for the dice of (`MusicCueView::at_seq`).
        at_seq: u64,
    },
    /// Fade the cue out: the host asked for silence.
    Stop { crossfade_ms: u32 },
    /// Play a one-shot over the music and duck the music under it.
    Stinger {
        kind: String,
        track: String,
        address: String,
        gain: f32,
        duck_ms: u32,
        /// The feed event it waits for the dice of (`StingerView::at_seq`).
        at_seq: u64,
    },
    /// A stinger read too late to land with its moment.
    SkipStinger { kind: String, age_ms: u64 },
}

/// The fade a stop uses when the host's view carries no music at all, in milliseconds.
pub const SILENCE_FADE_MS: u32 = 1_500;

/// The music the page plays, as far as it has followed the host.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MusicFollower {
    epoch: Option<u64>,
    /// The cue playing: its seq, and the crossfade it ends with.
    cue: Option<(u64, u32)>,
    stingers: BTreeSet<u64>,
}

impl MusicFollower {
    /// What to do for the host's `music` now.
    pub fn follow(&mut self, music: Option<&MusicView>) -> Vec<MusicAction> {
        let Some(music) = music else {
            return self.stop(SILENCE_FADE_MS).into_iter().collect();
        };
        let mut actions = Vec::new();
        if self.epoch != Some(music.epoch) {
            self.epoch = Some(music.epoch);
            self.stingers.clear();
            if music.cue.is_none() {
                actions.extend(self.stop(SILENCE_FADE_MS));
            }
            self.cue = self.cue.map(|(_, fade)| (u64::MAX, fade));
        }
        match &music.cue {
            Some(cue) if self.cue.map(|(seq, _)| seq) != Some(cue.seq) => {
                self.cue = Some((cue.seq, cue.crossfade_ms));
                let length = u64::from(cue.loop_ms);
                let into = u64::from(cue.offset_ms) + cue.elapsed_ms;
                let position_ms = if cue.looping && length > 0 {
                    into % length
                } else {
                    into
                };
                actions.push(MusicAction::Start {
                    track: cue.track.clone(),
                    address: cue.address.clone(),
                    position_ms,
                    loop_ms: cue.loop_ms,
                    looping: cue.looping,
                    crossfade_ms: cue.crossfade_ms,
                    gain: cue.gain,
                    at_seq: cue.at_seq,
                });
            }
            Some(_) => {}
            None => actions.extend(self.stop(self.cue.map_or(0, |(_, fade)| fade))),
        }
        for stinger in &music.stingers {
            if self.stingers.len() >= MOST_STINGERS || !self.stingers.insert(stinger.seq) {
                continue;
            }
            actions.push(if stinger.age_ms > STALE_STINGER_MS {
                MusicAction::SkipStinger {
                    kind: stinger.kind.clone(),
                    age_ms: stinger.age_ms,
                }
            } else {
                MusicAction::Stinger {
                    kind: stinger.kind.clone(),
                    track: stinger.track.clone(),
                    address: stinger.address.clone(),
                    gain: stinger.gain,
                    duck_ms: stinger.duck_ms,
                    at_seq: stinger.at_seq,
                }
            });
        }
        actions
    }

    fn stop(&mut self, crossfade_ms: u32) -> Option<MusicAction> {
        self.cue.take().map(|_| MusicAction::Stop { crossfade_ms })
    }
}

/// How close two stingers are to mark one moment, in milliseconds: only one of them sounds.
pub const STINGER_MOMENT_MS: f64 = 2_500.0;

/// The stinger kinds (the music table's, and the critical and fumble sounds), most important
/// first: the battle's end, a hero's death, a hero's fall, a boss's kill, a critical or a fumble,
/// the battle's start. A kind not listed ranks under them all.
const STINGER_PRIORITY: [&str; 8] = [
    "defeat",
    "victory",
    "hero_dead",
    "hero_down",
    "boss_down",
    "critical",
    "fumble",
    "battle_start",
];

/// Stinger `kind`'s priority: higher sounds over lower in one moment.
pub fn stinger_rank(kind: &str) -> usize {
    STINGER_PRIORITY
        .iter()
        .position(|listed| *listed == kind)
        .map_or(0, |index| STINGER_PRIORITY.len() - index)
}

/// The stingers sounded lately, so one moment sounds one stinger: the most important.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StingerMoments {
    /// When each stinger of the last moment sounded, with its rank.
    sounded: Vec<(f64, usize)>,
}

impl StingerMoments {
    /// Whether a stinger of `kind` sounds at `at_ms`, taking the moment if it does. It does not
    /// when one of at least its rank sounded within [`STINGER_MOMENT_MS`], nor while one of a
    /// higher rank is `waiting` to sound (it marks the same moment and sounds instead). A higher
    /// stinger is never held back by a lower one already sounding.
    pub fn admit<'a>(
        &mut self,
        kind: &str,
        at_ms: f64,
        waiting: impl IntoIterator<Item = &'a str>,
    ) -> bool {
        let rank = stinger_rank(kind);
        self.sounded
            .retain(|(sounded_ms, _)| at_ms - sounded_ms < STINGER_MOMENT_MS);
        let outranked = self.sounded.iter().any(|(_, sounded)| *sounded >= rank)
            || waiting.into_iter().any(|other| stinger_rank(other) > rank);
        if !outranked {
            self.sounded.push((at_ms, rank));
        }
        !outranked
    }

    /// Forgets the stingers sounded (a restarted battle).
    pub fn clear(&mut self) {
        self.sounded.clear();
    }
}

/// The DM's lines the page took to play, so each is heard at most once: a line numbered at or
/// under the newest taken (a re-read, a held line handed over again) is a repeat. A restarted
/// battle counts its lines from the start again (`clear`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct NarrationOnce {
    newest: Option<u64>,
}

impl NarrationOnce {
    /// Whether line `number` is new, taking it if it is.
    pub fn take(&mut self, number: u64) -> bool {
        if self.newest.is_some_and(|newest| number <= newest) {
            return false;
        }
        self.newest = Some(number);
        true
    }

    pub fn clear(&mut self) {
        self.newest = None;
    }
}
