//! One host tick can resolve several actions. Keep each contact available to the
//! animator and the lens until its recoil, even if the next roll is already known.
use std::collections::VecDeque;

#[derive(Clone, Copy)]
struct Beat {
    seq: u64,
    impact: f64,
    release: Option<f64>,
    hit_reveal: Option<f64>,
}

impl Beat {
    fn matte_start(self) -> Option<f64> {
        // The verdict is public at release. Begin fading then, even when
        // a long crossing leaves more than 480 ms before the reaction.
        let lead = self.impact - 480.;
        self.hit_reveal
            .map(|at| at.max(self.release.map_or(lead, |r| r.min(lead))))
    }
}

#[derive(Default)]
pub struct Exchange {
    beats: VecDeque<Beat>,
}

impl Exchange {
    pub fn clear(&mut self) {
        self.beats.clear();
    }

    pub fn push(&mut self, seq: u64, impact: f64, release: Option<f64>) {
        // A spell line and its attack roll can describe the same impact. Keep the
        // detailed roll, with the same tie-breaking order as the host feed.
        if self
            .beats
            .back()
            .is_some_and(|last| impact <= last.impact + 1.)
        {
            self.beats.pop_back();
        }
        self.beats.push_back(Beat {
            seq,
            impact,
            release,
            hit_reveal: None,
        });
    }

    /// Arm only the last enqueued, confirmed hit. Never reveal
    /// the result with a HUD transition before the attack die settles.
    pub fn mark_hit(&mut self, reveal_ms: f64) {
        if let Some(beat) = self.beats.back_mut() {
            beat.hit_reveal = Some(reveal_ms);
        }
    }

    pub fn letterbox(&self, now_ms: f64) -> bool {
        self.beats.front().is_some_and(|beat| {
            beat.matte_start()
                .is_some_and(|at| now_ms >= at && now_ms < beat.impact + 540.)
        })
    }

    /// Stay in the same composition while the next attack die of a
    /// combination is on screen. Independent of whether that attack hits.
    pub fn continues_roll(&self, now_ms: f64, attack: Option<u64>) -> bool {
        self.beats.front().is_some_and(|beat| {
            attack == Some(beat.seq) && (0. ..=2400.).contains(&(beat.impact - now_ms))
        })
    }

    /// Time the horizontal move to the same confirmed beat as the bars.
    /// Give the turn order its space back before it becomes opaque.
    pub fn hit_pan(&self, now_ms: f64) -> f32 {
        let Some(beat) = self.beats.front() else {
            return 0.;
        };
        let Some(at) = beat.matte_start() else {
            return 0.;
        };
        let ease = |t: f64| {
            let x = t.clamp(0., 1.) as f32;
            x * x * (3. - 2. * x)
        };
        ease((now_ms - at) / 390.) * (1. - ease((now_ms - beat.impact - 305.) / 490.))
    }

    pub fn advance(&mut self, now_ms: f64, attack: Option<u64>) {
        while let [first, next, ..] = self.beats.make_contiguous() {
            // Hold at least the first 420 ms of the recoil on long beats.
            // For quick combinations use half the interval between blows.
            let recoil = (0.5 * (next.impact - first.impact)).min(420.);
            // After a fall the stage can trail the dice clock. As soon
            // as the next attack card is up, release the old target after
            // recoil. Never skip a hit or infer a beat from a damage die.
            let setup = if attack == Some(next.seq) {
                now_ms
            } else {
                next.release.unwrap_or(next.impact) - 1500.
            };
            if now_ms < (first.impact + recoil).max(setup) {
                break;
            }
            self.beats.pop_front();
        }
    }

    pub fn contact(&self) -> Option<(u64, f64)> {
        self.beats.front().map(|b| (b.seq, b.impact))
    }

    pub fn release(&self) -> Option<(u64, f64)> {
        let b = self.beats.front()?;
        Some((b.seq, b.release?))
    }
}
