//! Paced tick scheduling, timeline advancement, and post-tick presentation triggers.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use df_battle_script::BattleError;

use crate::dice::DicePoll;
use crate::hand::HandState;
use crate::replay::Advance;
use crate::tempo::compose;

use super::{Arena, ArenaError, record};

impl Arena {
    /// One paced tick; a divergence pauses the battle where it was found. An opening shown while
    /// the tick waited for the timeline (a restart) holds it: it plays nothing.
    ///
    /// Only notifies watchers when battle state, tick error, composed music, or opening hold
    /// actually changed (`ALPHA-161`).
    async fn advance(&self, opening_resumed: bool) {
        let (level, opening) = (self.level.clone(), Arc::clone(&self.opening));
        let outcome = self
            .with_timeline(move |runtime, timeline| {
                let poll = opening
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .poll(&level, Instant::now());
                if poll == DicePoll::Held {
                    return Ok((Advance::default(), timeline.is_live(), false));
                }
                let advance = timeline.advance(runtime)?;
                Ok((advance, timeline.is_live(), poll == DicePoll::Resumed))
            })
            .await;
        let (outcome, is_live, changed, diverged, ended, inner_opening_resumed) = match outcome {
            Ok((
                Advance {
                    diverged: true,
                    changed,
                    ended,
                    ..
                },
                live,
                resumed,
            )) => {
                self.set_paused(Some(true));
                (Ok(()), live, changed, true, ended, resumed)
            }
            Ok((
                Advance {
                    error: Some(message),
                    changed,
                    ended,
                    ..
                },
                live,
                resumed,
            )) => (
                Err(ArenaError::Runtime(BattleError::Script { message })),
                live,
                changed,
                false,
                ended,
                resumed,
            ),
            Ok((
                Advance {
                    error: None,
                    changed,
                    ended,
                    ..
                },
                live,
                resumed,
            )) => (Ok(()), live, changed, false, ended, resumed),
            Err(error) => (Err(error), false, false, false, false, false),
        };
        if is_live && ended {
            self.ended.store(true, Ordering::Release);
        }
        let tick_error_changed = self.note_tick(outcome);
        let composed_count = compose::installed().map_or(0, |composer| composer.composed().len());
        let composed_changed = self
            .last_composed_count
            .swap(composed_count, Ordering::Relaxed)
            != composed_count;
        if !changed
            && !diverged
            && !tick_error_changed
            && !composed_changed
            && !opening_resumed
            && !inner_opening_resumed
        {
            return;
        }
        let runtime = Arc::clone(&self.runtime);
        let post_tick = tokio::task::spawn_blocking(move || {
            let hand = HandState::read(&runtime);
            let snapshot = runtime.snapshot().map(Arc::new);
            (hand, snapshot)
        })
        .await;
        if let Ok((hand, snapshot)) = post_tick {
            // A hand that cannot be read now is read again after the next tick; its offer is
            // logged then.
            if let Ok(state) = hand {
                self.hand_offers.note(&self.level, &state);
            }
            if let Ok(snapshot) = snapshot {
                let dice_hold_ms = self.hold_for_dice_with(Arc::clone(&snapshot)).await;
                self.hold_for_moves_with(&snapshot, dice_hold_ms);
                self.narrate_with(&snapshot, is_live);
                // The music hears every tick, whether or not a page is watching.
                let has_music = self
                    .music
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .is_some();
                if has_music {
                    self.music(&snapshot);
                }
            }
        }
        self.notify();
    }

    /// Logs a tick's outcome when it differs from the last one logged; returns whether it changed.
    fn note_tick(&self, outcome: Result<(), ArenaError>) -> bool {
        let error = outcome.err().map(|error| error.to_string());
        let mut last = self
            .last_tick_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *last == error {
            return false;
        }
        match &error {
            Some(error) => record(format!(
                "BATTLE tick_failed level={} error={error:?}",
                self.level
            )),
            None => record(format!("BATTLE tick_recovered level={}", self.level)),
        }
        *last = error;
        true
    }
}

pub(super) async fn paced_ticks(arena: Weak<Arena>, tick: Duration) {
    let mut pace = tokio::time::interval(tick);
    pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        if let Some(strong) = arena.upgrade() {
            if strong.is_ended() {
                let wake = strong.wake_ticks();
                drop(strong);
                wake.notified().await;
                pace.reset();
                continue;
            }
            drop(strong);
        } else {
            return;
        }
        pace.tick().await;
        let Some(arena) = arena.upgrade() else {
            return;
        };
        if arena.is_ended() {
            continue;
        }
        // Every hold is polled every tick, so each logs its own end.
        let (dice, moves, narration) = (
            arena.holds_dice(),
            arena.holds_moves(),
            arena.holds_narration(),
        );
        if arena.paused() {
            continue;
        }
        let opening_poll = arena.opening_poll();
        if opening_poll == DicePoll::Held || dice || moves || narration {
            if opening_poll == DicePoll::Resumed {
                arena.notify();
            }
            continue;
        }
        arena.advance(opening_poll == DicePoll::Resumed).await;
    }
}
