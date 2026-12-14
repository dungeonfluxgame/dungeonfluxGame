//! The sound mixer's meters, without the browser: a bus's loudness from the K-weighted samples
//! the page reads off it each frame (momentary over 400 ms, short-term over 3 s, after ITU-R
//! BS.1770 but over frame-sized blocks rather than gated 100 ms ones, so "LUFS-ish"), its peak
//! with a hold, and its loudest moment of the last 20 s; and the balance of the buses against the
//! effects' loudest moments, which is how far the ambience and the music sit under the action.
//! Also the mix's fixed points: a decoded file's integrated loudness (BS.1770, gated), so every
//! music track and DM's line plays at one reference level however loud its file is, and the
//! ducks holding a bus down, the deepest winning, so a short deep duck never ends a longer one.
use std::collections::VecDeque;

use crate::audio::Bus;

/// The momentary window, in milliseconds.
pub const MOMENTARY_MS: f64 = 400.0;
/// The short-term window, in milliseconds.
pub const SHORT_TERM_MS: f64 = 3_000.0;
/// How long a peak is held, in milliseconds.
pub const PEAK_HOLD_MS: f64 = 1_500.0;
/// How far back a bus's loudest moment is remembered, in milliseconds.
pub const MOMENT_MEMORY_MS: f64 = 20_000.0;
/// The quietest level the meters show; anything under reads as silence.
pub const FLOOR_DB: f64 = -70.0;

/// The loudness of a block whose channels' mean squares sum to `mean_square`, in LUFS; `None`
/// for silence.
pub fn lufs(mean_square: f64) -> Option<f64> {
    let level = -0.691 + 10.0 * mean_square.log10();
    (mean_square > 0.0 && level > FLOOR_DB).then_some(level)
}

/// The mean square of `samples`.
pub fn mean_square(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples
        .iter()
        .map(|sample| f64::from(*sample) * f64::from(*sample))
        .sum::<f64>()
        / samples.len() as f64
}

/// The largest absolute sample of `samples`.
pub fn peak(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0, |loudest: f32, sample| loudest.max(sample.abs()))
}

/// `gain` in decibels; `None` for silence.
pub fn decibels(gain: f32) -> Option<f64> {
    let level = 20.0 * f64::from(gain).log10();
    (gain > 0.0 && level > FLOOR_DB).then_some(level)
}

/// One bus's meter: its blocks, peaks and momentary loudness, each kept as long as it counts.
#[derive(Debug, Clone, Default)]
pub struct Levels {
    /// Each block's time and its channels' summed K-weighted mean square.
    blocks: VecDeque<(f64, f64)>,
    /// Each block's time and sample peak.
    peaks: VecDeque<(f64, f32)>,
    /// Each block's time and momentary loudness.
    moments: VecDeque<(f64, f64)>,
}

impl Levels {
    /// Adds the block read at `at_ms`: its channels' summed K-weighted mean square and its peak.
    pub fn add(&mut self, at_ms: f64, mean_square: f64, peak: f32) {
        self.blocks.push_back((at_ms, mean_square));
        self.peaks.push_back((at_ms, peak));
        trim(&mut self.blocks, at_ms - SHORT_TERM_MS);
        trim(&mut self.peaks, at_ms - PEAK_HOLD_MS);
        if let Some(momentary) = self.momentary(at_ms) {
            self.moments.push_back((at_ms, momentary));
        }
        trim(&mut self.moments, at_ms - MOMENT_MEMORY_MS);
    }

    /// The loudness over the last [`MOMENTARY_MS`] before `now_ms`, in LUFS.
    pub fn momentary(&self, now_ms: f64) -> Option<f64> {
        self.over(now_ms - MOMENTARY_MS)
    }

    /// The loudness over the last [`SHORT_TERM_MS`] before `now_ms`, in LUFS.
    pub fn short_term(&self, now_ms: f64) -> Option<f64> {
        self.over(now_ms - SHORT_TERM_MS)
    }

    /// The highest sample peak of the last [`PEAK_HOLD_MS`], in dBFS.
    pub fn peak_db(&self) -> Option<f64> {
        decibels(
            self.peaks
                .iter()
                .fold(0.0, |loudest, (_, peak)| loudest.max(*peak)),
        )
    }

    /// The loudest momentary loudness of the last [`MOMENT_MEMORY_MS`], in LUFS.
    pub fn loudest_moment(&self) -> Option<f64> {
        self.moments
            .iter()
            .map(|(_, loudness)| *loudness)
            .max_by(f64::total_cmp)
    }

    /// Forgets everything (a bus muted, the meters closed).
    pub fn clear(&mut self) {
        self.blocks.clear();
        self.peaks.clear();
        self.moments.clear();
    }

    fn over(&self, from_ms: f64) -> Option<f64> {
        let (sum, count) = self
            .blocks
            .iter()
            .filter(|(at_ms, _)| *at_ms > from_ms)
            .fold((0.0, 0_usize), |(sum, count), (_, block)| {
                (sum + block, count + 1)
            });
        (count > 0).then(|| lufs(sum / count as f64)).flatten()
    }
}

fn trim<T>(entries: &mut VecDeque<(f64, T)>, before_ms: f64) {
    while entries
        .front()
        .is_some_and(|(at_ms, _)| *at_ms <= before_ms)
    {
        entries.pop_front();
    }
}

/// How far `steady` (a bus's short-term loudness) sits under `moments` (the effects' loudest
/// moment), in dB; positive when it is under. `None` while either is silent.
pub fn under(moments: Option<f64>, steady: Option<f64>) -> Option<f64> {
    Some(moments? - steady?)
}

/// The K-weighting's high shelf and high pass (ITU-R BS.1770): the live meters' Web Audio biquads
/// and [`integrated_loudness`] use the same values.
pub const K_SHELF_HZ: f32 = 1_681.974;
pub const K_SHELF_DB: f32 = 3.999_843_8;
pub const K_HIGH_PASS_HZ: f32 = 38.135_47;
pub const K_HIGH_PASS_Q: f32 = 0.500_327;
/// The shelf's Q and its band gain's exponent in the bilinear derivation that reproduces the
/// BS.1770 coefficients at 48 kHz (Brecht De Man's).
const K_SHELF_Q: f64 = 0.707_175_236_955_419_6;
const K_SHELF_BAND_EXPONENT: f64 = 0.499_666_774_154_541_6;
/// A gating block, and the step between blocks (75% overlap), in milliseconds (BS.1770).
const GATE_BLOCK_MS: usize = 400;
const GATE_STEP_MS: usize = 100;
/// The relative gate: blocks this far under the ungated loudness are left out, in LU.
const RELATIVE_GATE_LU: f64 = 10.0;

/// Where every music track plays before its cue's volume and the faders, in LUFS: EBU R128's
/// programme level, where the library was mastered; a track composed louder is brought down.
pub const MUSIC_LUFS: f64 = -23.0;
/// Where every DM's line plays before the voice fader, in LUFS: the anchor the mix is balanced
/// around (the supplier's clips measure -19.9 to -21.8).
pub const NARRATION_LUFS: f64 = -21.0;
/// The most a file is matched to its reference either way, in dB, so a near-silent file is never
/// lifted into noise.
pub const MOST_MATCH_DB: f64 = 18.0;
/// How far the buses go down under the DM's line, as shares of their level: the ambience -12 dB,
/// the music -8 dB, so the fight music sits about 22 LU under the voice while it speaks.
// Narration goes straight into the voice fader, bypassing its duck node. Creature
// voices use the duck node, so speech remains clear even over an existing reaction.
pub const NARRATION_DUCK: [(Bus, f32); 4] = [
    (Bus::Ambience, 0.25),
    (Bus::Music, 0.4),
    (Bus::Voice, 0.20),
    (Bus::Sfx, 0.55),
];

/// One second-order filter section, transposed direct form II.
struct Biquad {
    feed_forward: [f64; 3],
    feedback: [f64; 2],
    state: [f64; 2],
}

impl Biquad {
    fn new(feed_forward: [f64; 3], feedback: [f64; 3]) -> Self {
        let [first, second, third] = feed_forward;
        let [lead, one, two] = feedback;
        Self {
            feed_forward: [first / lead, second / lead, third / lead],
            feedback: [one / lead, two / lead],
            state: [0.0; 2],
        }
    }

    /// The K-weighting's high shelf at `sample_rate`.
    fn shelf(sample_rate: f64) -> Self {
        let warped = warp(f64::from(K_SHELF_HZ), sample_rate);
        let high = 10f64.powf(f64::from(K_SHELF_DB) / 20.0);
        let band = high.powf(K_SHELF_BAND_EXPONENT);
        let (lean, square) = (warped / K_SHELF_Q, warped * warped);
        Self::new(
            [
                high + band * lean + square,
                2.0 * (square - high),
                high - band * lean + square,
            ],
            [
                1.0 + lean + square,
                2.0 * (square - 1.0),
                1.0 - lean + square,
            ],
        )
    }

    /// The K-weighting's high pass at `sample_rate`.
    fn high_pass(sample_rate: f64) -> Self {
        let warped = warp(f64::from(K_HIGH_PASS_HZ), sample_rate);
        let (lean, square) = (warped / f64::from(K_HIGH_PASS_Q), warped * warped);
        let lead = 1.0 + lean + square;
        // BS.1770's high pass passes at unity, unnormalised by its lead feedback coefficient.
        Self::new(
            [lead, -2.0 * lead, lead],
            [lead, 2.0 * (square - 1.0), 1.0 - lean + square],
        )
    }

    fn filter(&mut self, sample: f64) -> f64 {
        let [first, second, third] = self.feed_forward;
        let [one, two] = self.feedback;
        let out = first * sample + self.state[0];
        self.state[0] = second * sample - one * out + self.state[1];
        self.state[1] = third * sample - two * out;
        out
    }
}

/// The bilinear transform's prewarped `frequency_hz` at `sample_rate`.
fn warp(frequency_hz: f64, sample_rate: f64) -> f64 {
    (std::f64::consts::PI * frequency_hz / sample_rate).tan()
}

/// The integrated loudness of a decoded file's `channels` at `sample_rate`, in LUFS (BS.1770:
/// K-weighted, 400 ms blocks every 100 ms, gated at -70 LUFS and 10 LU under the ungated level).
/// `None` for silence or a file shorter than one block.
pub fn integrated_loudness(channels: &[Vec<f32>], sample_rate: f32) -> Option<f64> {
    let rate = f64::from(sample_rate);
    let step = (rate * GATE_STEP_MS as f64 / 1000.0).round() as usize;
    let length = channels.iter().map(Vec::len).min()?;
    if step == 0 || length < step * (GATE_BLOCK_MS / GATE_STEP_MS) {
        return None;
    }
    // Each step's K-weighted energy, summed over the channels.
    let mut steps = vec![0.0; length / step];
    for channel in channels {
        let (mut shelf, mut high_pass) = (Biquad::shelf(rate), Biquad::high_pass(rate));
        for (index, sample) in channel[..steps.len() * step].iter().enumerate() {
            let weighted = high_pass.filter(shelf.filter(f64::from(*sample)));
            steps[index / step] += weighted * weighted;
        }
    }
    let per_block = GATE_BLOCK_MS / GATE_STEP_MS;
    let block_length = (step * per_block) as f64;
    let blocks: Vec<f64> = steps
        .windows(per_block)
        .map(|window| window.iter().sum::<f64>() / block_length)
        .filter(|energy| lufs(*energy).is_some())
        .collect();
    let mean = |energies: &mut dyn Iterator<Item = f64>| {
        let (sum, count) = energies.fold((0.0, 0_usize), |(sum, count), energy| {
            (sum + energy, count + 1)
        });
        (count > 0).then(|| sum / count as f64)
    };
    let ungated = lufs(mean(&mut blocks.iter().copied())?)?;
    let threshold = ungated - RELATIVE_GATE_LU;
    let gated = mean(
        &mut blocks
            .iter()
            .copied()
            .filter(|energy| lufs(*energy).is_some_and(|level| level > threshold)),
    )?;
    lufs(gated)
}

/// The gain that brings a file measured at `measured` LUFS to `reference` LUFS, in dB, at most
/// [`MOST_MATCH_DB`] either way; 0 for a file that could not be measured.
pub fn matched_gain_db(measured: Option<f64>, reference: f64) -> f64 {
    measured.map_or(0.0, |measured| {
        (reference - measured).clamp(-MOST_MATCH_DB, MOST_MATCH_DB)
    })
}

/// The ducks holding one bus down: each holds it at its share of its level until it ends, and
/// the bus sits at the deepest one still holding, so a short deep duck (a stinger) never ends a
/// longer shallow one (the DM's line) early.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ducks {
    /// Each duck's share and end, in seconds on the audio clock; none deeper and longer than
    /// another is kept.
    holding: Vec<(f32, f64)>,
}

impl Ducks {
    /// Adds a duck to `share` from `now_s` until `until_s`, and gives the bus's steps from now:
    /// each a moment and the share it goes to, the last back to 1 (its own level). `None` when a
    /// duck at least as deep already holds it at least as long: nothing changes.
    pub fn add(&mut self, share: f32, now_s: f64, until_s: f64) -> Option<Vec<(f64, f32)>> {
        self.holding.retain(|(_, end_s)| *end_s > now_s);
        if self
            .holding
            .iter()
            .any(|(deeper, end_s)| *deeper <= share && *end_s >= until_s)
        {
            return None;
        }
        self.holding
            .retain(|(shallower, end_s)| !(*shallower >= share && *end_s <= until_s));
        self.holding.push((share, until_s));
        let at = |moment_s: f64| {
            self.holding
                .iter()
                .filter(|(_, end_s)| *end_s > moment_s)
                .map(|(share, _)| *share)
                .fold(1.0, f32::min)
        };
        let mut ends: Vec<f64> = self.holding.iter().map(|(_, end_s)| *end_s).collect();
        ends.sort_by(f64::total_cmp);
        let mut steps = vec![(now_s, at(now_s))];
        for end_s in ends {
            let share = at(end_s);
            if steps.last().is_some_and(|(_, last)| *last != share) {
                steps.push((end_s, share));
            }
        }
        Some(steps)
    }
}
