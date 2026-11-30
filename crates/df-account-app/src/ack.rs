//! When the page tells the server that it drew a step of the table. The runtime owns the browser
//! (the DOM, the request, the timer); this owns the rule, and is tested without a browser: a step
//! is reported only once it is drawn, counts as reported only once the server accepted the report,
//! and a lost report is sent again after a growing, bounded wait.

use crate::wire_campaign::PlacementKind;

/// A step of a table as the page shows it: session, revision and state.
pub(crate) type Step = (String, u64, PlacementKind);

/// The waits before each new try after a failed report, in milliseconds. The report of one step is
/// tried once and then once per entry; after the last one the step stays unreported until the table
/// moves to another step.
pub(crate) const RETRY_BACKOFF_MS: [u64; 4] = [1_000, 2_000, 4_000, 8_000];

/// The step last reported or being reported, and the state of its report.
#[derive(Debug, Default)]
pub(crate) struct AckTracker {
    /// The step the following fields are about (session and revision).
    target: Option<(String, u64)>,
    is_drawn: bool,
    is_accepted: bool,
    is_in_flight: bool,
    failures: usize,
    retry_at_ms: u64,
}

impl AckTracker {
    /// The page was rendered (`is_drawn`: the DOM now shows the tree) and the model shows `shown`.
    /// Returns the step to report now, if there is one.
    pub(crate) fn rendered(
        &mut self,
        shown: Option<Step>,
        is_drawn: bool,
        now_ms: u64,
    ) -> Option<Step> {
        let Some(step) = shown else {
            *self = Self::default();
            return None;
        };
        let key = (step.0.clone(), step.1);
        if self.target.as_ref() != Some(&key) {
            *self = Self {
                target: Some(key),
                ..Self::default()
            };
        }
        self.is_drawn = is_drawn;
        self.due(step, now_ms)
    }

    /// A retry timer fired: the step to report now, if it is still the one shown and drawn.
    pub(crate) fn retry(&mut self, shown: Option<Step>, now_ms: u64) -> Option<Step> {
        let step = shown?;
        if self.target != Some((step.0.clone(), step.1)) {
            return None;
        }
        self.due(step, now_ms)
    }

    fn due(&mut self, step: Step, now_ms: u64) -> Option<Step> {
        let is_waiting = self.failures > 0 && now_ms < self.retry_at_ms;
        let is_given_up = self.failures > RETRY_BACKOFF_MS.len();
        if !self.is_drawn || self.is_accepted || self.is_in_flight || is_waiting || is_given_up {
            return None;
        }
        self.is_in_flight = true;
        Some(step)
    }

    /// The report of `session_id` at `revision` was answered (`is_accepted`) or lost. Returns how
    /// long to wait before trying again when it failed and there are tries left.
    pub(crate) fn answered(
        &mut self,
        session_id: &str,
        revision: u64,
        is_accepted: bool,
        now_ms: u64,
    ) -> Option<u64> {
        if self.target != Some((session_id.to_owned(), revision)) {
            return None;
        }
        self.is_in_flight = false;
        if is_accepted {
            self.is_accepted = true;
            self.failures = 0;
            return None;
        }
        let Some(wait) = RETRY_BACKOFF_MS.get(self.failures).copied() else {
            // Out of tries: this step stays unreported until the table moves to another one.
            self.failures = RETRY_BACKOFF_MS.len() + 1;
            return None;
        };
        self.failures += 1;
        self.retry_at_ms = now_ms + wait;
        Some(wait)
    }

    /// Everything in flight was cancelled (the page left): nothing is awaited, nothing is kept.
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Whether the current step's report was accepted.
    #[cfg(test)]
    pub(crate) fn is_accepted(&self) -> bool {
        self.is_accepted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(revision: u64) -> Option<Step> {
        Some(("s".to_owned(), revision, PlacementKind::Ready))
    }

    #[test]
    fn a_step_is_reported_once_it_is_drawn_and_counted_only_when_accepted() {
        let mut ack = AckTracker::default();
        assert_eq!(ack.rendered(step(1), false, 0), None, "not drawn yet");
        assert_eq!(ack.rendered(step(1), true, 0), step(1));
        assert_eq!(ack.rendered(step(1), true, 1), None, "one report in flight");
        assert_eq!(ack.answered("s", 1, true, 2), None);
        assert!(ack.is_accepted());
        assert_eq!(
            ack.rendered(step(1), true, 3),
            None,
            "accepted: never again"
        );
        assert_eq!(ack.rendered(step(2), true, 4), step(2), "a new revision");
    }

    #[test]
    fn a_lost_report_is_tried_again_after_a_growing_bounded_wait() {
        let mut ack = AckTracker::default();
        assert_eq!(ack.rendered(step(1), true, 0), step(1));
        let mut now = 0;
        for wait in RETRY_BACKOFF_MS {
            assert_eq!(ack.answered("s", 1, false, now), Some(wait));
            assert_eq!(ack.retry(step(1), now + wait - 1), None, "too early");
            now += wait;
            assert_eq!(ack.retry(step(1), now), step(1));
        }
        assert_eq!(ack.answered("s", 1, false, now), None, "out of tries");
        assert_eq!(ack.retry(step(1), now + 60_000), None);
        assert_eq!(ack.rendered(step(1), true, now + 60_000), None);
        assert!(!ack.is_accepted());
        assert_eq!(ack.rendered(step(2), true, now + 60_001), step(2));
    }

    #[test]
    fn a_step_that_is_not_drawn_is_never_reported_and_a_later_draw_reports_it() {
        let mut ack = AckTracker::default();
        assert_eq!(ack.rendered(step(1), false, 0), None);
        assert_eq!(ack.retry(step(1), 10), None);
        assert_eq!(ack.rendered(step(1), true, 20), step(1));
    }

    #[test]
    fn leaving_the_table_or_cancelling_forgets_the_report() {
        let mut ack = AckTracker::default();
        assert_eq!(ack.rendered(step(1), true, 0), step(1));
        assert_eq!(ack.rendered(None, true, 1), None);
        assert_eq!(
            ack.rendered(step(1), true, 2),
            step(1),
            "reported again after leaving"
        );
        ack.reset();
        assert_eq!(ack.answered("s", 1, true, 3), None);
        assert!(!ack.is_accepted());
    }
}
