//! Pace the entire creator before animation, physics or GPU work. The
//! simulation clock absorbs rAF jitter. Measurements always use the original
//! browser timestamps of frames that actually reached queue.present.
use crate::pacing::{EARLY_TOLERANCE_MS, FrameLock, Pacer};

pub(super) struct Timing {
    pacer: Pacer,
    tick_ms: Option<f64>,
    residual_ms: f64,
    presented_ms: Option<f64>,
    elapsed_ms: f64,
    peak_ms: f64,
    intervals: u32,
}

pub(super) struct Reading {
    pub fps: f64,
    pub mean_ms: f64,
    pub peak_ms: f64,
}

impl Timing {
    pub fn new(capped: bool) -> Self {
        Self {
            pacer: Pacer::new(if capped {
                FrameLock::Fps30
            } else {
                FrameLock::Unlocked
            }),
            tick_ms: None,
            residual_ms: 0.0,
            presented_ms: None,
            elapsed_ms: 0.0,
            peak_ms: 0.0,
            intervals: 0,
        }
    }

    pub fn capped(&self) -> bool {
        self.pacer.lock() == FrameLock::Fps30
    }

    /// A fixed, reproducible rotation for the outer party. None preserves
    /// the selected solver settings, including all center-hero iterations.
    pub fn party_corrections(&self, gameplay_frame: Option<usize>, actor: usize) -> Option<u32> {
        let frame = gameplay_frame?;
        if !self.capped() || actor == 0 {
            return None;
        }
        Some(u32::from(frame % 3 == (actor - 1) % 3))
    }

    /// None skips this display tick. The first tick establishes the epoch.
    pub fn begin(&mut self, now_ms: f64) -> Option<f64> {
        let target = self.pacer.lock().interval_ms();
        if let Some(last) = self.tick_ms {
            let gap = now_ms - last;
            // Avoid back-to-back catch-up frames when a deadline passed
            // during a stall. Still permit the 20/40 ms cadence at 50 Hz.
            if gap <= 0.0 || target.is_some_and(|period| gap + EARLY_TOLERANCE_MS < 0.70 * period) {
                return None;
            }
        }
        self.pacer.due(now_ms)?;
        let Some(last) = self.tick_ms.replace(now_ms) else {
            return Some(0.0);
        };
        let elapsed = now_ms - last + self.residual_ms;
        if let Some(period) = target
            && (elapsed - period).abs() <= EARLY_TOLERANCE_MS
        {
            // Carry fractional phase error forward. 33.4 ms from rAF must
            // not make a one-step 30 Hz cloth solver run two substeps.
            self.residual_ms = elapsed - period;
            return Some(period);
        }
        self.residual_ms = 0.0;
        Some(elapsed)
    }

    pub fn presented(&mut self, now_ms: f64) -> Option<(f64, Option<Reading>)> {
        let interval = now_ms - self.presented_ms.replace(now_ms)?;
        self.elapsed_ms += interval;
        self.peak_ms = self.peak_ms.max(interval);
        self.intervals += 1;
        let reading = (self.elapsed_ms >= 300.0).then(|| {
            let mean_ms = self.elapsed_ms / f64::from(self.intervals);
            let reading = Reading {
                fps: 1000.0 / mean_ms,
                mean_ms,
                peak_ms: self.peak_ms,
            };
            self.elapsed_ms = 0.0;
            self.peak_ms = 0.0;
            self.intervals = 0;
            reading
        });
        Some((interval, reading))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_capped_gameplay_rotates_one_correction_per_outer_actor_every_three_frames() {
        let capped = Timing::new(true);
        let unlocked = Timing::new(false);
        let mut totals = [0; 7];
        for frame in 0..90 {
            assert_eq!(capped.party_corrections(Some(frame), 0), None);
            let mut passes = 0;
            for (i, total) in totals.iter_mut().enumerate() {
                let actor = i + 1;
                assert_eq!(unlocked.party_corrections(Some(frame), actor), None);
                assert_eq!(capped.party_corrections(None, actor), None);
                let budget = capped.party_corrections(Some(frame), actor).unwrap();
                *total += budget;
                passes += budget;
            }
            assert!((2..=3).contains(&passes));
        }
        assert_eq!(totals, [30; 7]);
    }

    #[test]
    fn steady_and_jittered_displays_keep_phase() {
        for hz in [50, 60, 75, 90, 120, 144, 165, 240] {
            let mut clock = Timing::new(true);
            let mut count = 0;
            let mut elapsed = 0.0;
            for tick in 0..hz * 10 {
                let jitter = if hz == 120 {
                    [0.0, -0.5, 0.8, -1.1, 0.2][tick as usize % 5]
                } else {
                    0.0
                };
                let now = 1000.0 * f64::from(tick) / f64::from(hz) + jitter;
                if let Some(dt) = clock.begin(now) {
                    elapsed += dt;
                    assert!((elapsed - now).abs() <= EARLY_TOLERANCE_MS + 1e-6);
                    if hz == 120 && count > 0 {
                        assert_eq!(dt, 1000.0 / 30.0);
                    }
                    count += 1;
                }
            }
            assert_eq!(count, 300, "{hz} Hz");
        }
    }

    #[test]
    fn missed_slots_keep_elapsed_time_without_a_catch_up_burst() {
        let mut clock = Timing::new(true);
        assert_eq!(clock.begin(0.0), Some(0.0));
        assert!(clock.begin(16.67).is_none());
        assert_eq!(clock.begin(50.0), Some(50.0));
        assert!(clock.begin(66.67).is_none());
        assert!(clock.begin(83.33).is_some());
        assert!((clock.begin(200.0).unwrap() - (200.0 - 250.0 / 3.0)).abs() < 0.01);
        assert!(clock.begin(208.33).is_none());
        assert!(clock.begin(233.33).is_some());
    }

    #[test]
    fn presented_intervals_include_skipped_surfaces_and_ignore_simulation_rounding() {
        let mut clock = Timing::new(true);
        assert!(clock.capped());
        assert_eq!(clock.begin(0.0), Some(0.0));
        assert!(clock.presented(0.0).is_none());
        assert_eq!(clock.begin(33.4), Some(1000.0 / 30.0));
        assert_eq!(clock.presented(33.4).unwrap().0, 33.4);
        assert!(clock.begin(66.7).is_some());
        assert!(clock.begin(100.0).is_some());
        assert_eq!(clock.presented(100.0).unwrap().0, 66.6);
        let reading = clock.presented(300.0).unwrap().1.unwrap();
        assert_eq!(reading.mean_ms, 100.0);
        assert_eq!(reading.peak_ms, 200.0);
        assert_eq!(reading.fps, 10.0);
        clock = Timing::new(false);
        assert!(!clock.capped());
        assert_eq!(clock.begin(8000.0), Some(0.0));
        assert!(clock.presented(8000.0).is_none());
        assert_eq!(clock.begin(8008.5), Some(8.5));
    }
}
