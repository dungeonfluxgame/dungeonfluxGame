//! The one live handle of the session page's poll timer. Arming a new timer returns the handle it
//! replaces, which the runtime cancels, so at most one poll timer is ever live (the runtime owns
//! the browser handles; this owns the rule, and is tested without a browser).

/// The id of the live poll timer, if any.
#[derive(Debug, Default)]
pub(crate) struct PollTimer {
    live: Option<u64>,
}

impl PollTimer {
    /// Makes `id` the live timer and returns the one it replaces, which must be cancelled.
    pub(crate) fn replace(&mut self, id: u64) -> Option<u64> {
        self.live.replace(id)
    }

    /// Takes the live timer, if any, to cancel it.
    pub(crate) fn clear(&mut self) -> Option<u64> {
        self.live.take()
    }

    /// The timer `id` fired: it is no longer live.
    pub(crate) fn fired(&mut self, id: u64) {
        if self.live == Some(id) {
            self.live = None;
        }
    }

    /// The live timer's id.
    #[cfg(test)]
    pub(crate) fn live(&self) -> Option<u64> {
        self.live
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arming_a_new_timer_hands_back_the_one_to_cancel() {
        let mut timer = PollTimer::default();
        assert_eq!(timer.replace(1), None);
        assert_eq!(timer.replace(2), Some(1));
        assert_eq!(timer.replace(3), Some(2));
        assert_eq!(timer.live(), Some(3));
    }

    #[test]
    fn a_fired_timer_is_no_longer_live_and_a_stale_fire_changes_nothing() {
        let mut timer = PollTimer::default();
        timer.replace(1);
        timer.replace(2);
        timer.fired(1);
        assert_eq!(
            timer.live(),
            Some(2),
            "the replaced timer's fire is not the live one"
        );
        timer.fired(2);
        assert_eq!(timer.live(), None);
        assert_eq!(timer.replace(4), None, "nothing left to cancel");
    }

    #[test]
    fn clearing_hands_back_the_live_timer_once() {
        let mut timer = PollTimer::default();
        timer.replace(7);
        assert_eq!(timer.clear(), Some(7));
        assert_eq!(timer.clear(), None);
    }
}
