//! Following the music the host's tempo engine directs (`wire::MusicView`), kept free of the page
//! so it is tested natively: a cue plays from where the host says it is, so a reconnected page
//! joins in time; the same cue keeps playing across reads; a new cue crossfades in; a new epoch
//! (a restart, a seek, a loaded replay) drops the old cue and stingers; each stinger plays once,
//! unless it is too old to land with what it marks. The page plays what this says and decides
//! nothing else.
use std::collections::BTreeSet;

use crate::wire::MusicView;

/// A stinger older than this when the page reads it is skipped, in milliseconds.
pub const STALE_STINGER_MS: u64 = 1_500;
/// The most stingers of one epoch remembered as played.
const MOST_STINGERS: usize = 256;

/// What the music bus should do now.
#[derive(Clone, Debug, PartialEq)]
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
    },
    /// A stinger read too late to land with its moment.
    SkipStinger { kind: String, age_ms: u64 },
}

/// The fade a stop uses when the host's view carries no music at all, in milliseconds.
pub const SILENCE_FADE_MS: u32 = 1_500;

/// The music the page plays, as far as it has followed the host.
#[derive(Clone, Debug, Default, PartialEq)]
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
                }
            });
        }
        actions
    }

    fn stop(&mut self, crossfade_ms: u32) -> Option<MusicAction> {
        self.cue.take().map(|_| MusicAction::Stop { crossfade_ms })
    }
}
