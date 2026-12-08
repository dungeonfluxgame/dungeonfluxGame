//! The sound mixer's meters, without the browser: a bus's loudness from the K-weighted samples
//! the page reads off it each frame (momentary over 400 ms, short-term over 3 s, after ITU-R
//! BS.1770 but over frame-sized blocks rather than gated 100 ms ones, so "LUFS-ish"), its peak
//! with a hold, and its loudest moment of the last 20 s; and the balance of the buses against the
//! effects' loudest moments, which is how far the ambience and the music sit under the action.
use std::collections::VecDeque;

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
#[derive(Clone, Debug, Default)]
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
