//! Presentation hold clocks (opening, dice, moves, captions) and dice roll projection.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use df_battle_script::{BattleRuntime, BattleSnapshot};
use df_battlefield::dice_roll::RollView;
use df_battlefield::wire::BattleView;

use crate::dice::{DicePoll, maxima as dice_maxima};
use crate::intro::{HoldEnd, OpeningClock, opening_of};
use crate::models::{MoveHold, TimingContext};

use super::{Arena, record};

impl Arena {
    /// Stops the opening, dice, move and caption holds at `at`, the battle paused: the page's play
    /// clock stands still, so none of them may run out or end while it does.
    pub(super) fn freeze_holds(&self, at: Instant) {
        self.opening_clock().freeze(&self.level, at);
        self.dice_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .freeze(at);
        self.move_hold_now().freeze(at);
        self.caption_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .freeze(at);
    }

    /// Starts the holds again at `at`, each keeping the time it had left, so the page's dice,
    /// walks and caption resume where they stopped.
    pub(super) fn thaw_holds(&self, at: Instant) {
        self.opening_clock().thaw(&self.level, at);
        let by = self
            .dice_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .thaw(at);
        self.move_hold_now().thaw(at);
        self.caption_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .thaw(at);
        record(format!(
            "BATTLE pause resumed level={} paused_ms={}",
            self.level,
            by.as_millis()
        ));
    }

    pub(super) async fn advance_holds_to_snapshot(&self) {
        // What the battle was moved to has been played: only what plays from there holds the
        // ticks, for its own movers and rolls.
        let seen = self
            .snapshot()
            .await
            .ok()
            .and_then(|snapshot| snapshot.feed.iter().map(|event| event.seq).max())
            .unwrap_or(0);
        self.dice_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear_to(seen);
        self.move_hold_now().clear_to(seen);
    }

    /// Shows the opening the battle is at now (none when it is not at its start), holding its
    /// paced ticks for it; a battle that cannot be read shows none.
    pub(super) async fn show_opening(&self) {
        let (runtime, level, opening) = (
            Arc::clone(&self.runtime),
            self.level.clone(),
            Arc::clone(&self.opening),
        );
        // Work that stopped before showing shows no opening, as a battle that cannot be read.
        let _shown =
            tokio::task::spawn_blocking(move || show_opening_of(&opening, &level, &runtime)).await;
    }

    /// Ends the opening's hold for `reason`.
    pub(super) fn end_opening(&self, reason: HoldEnd) {
        self.opening_clock()
            .end(&self.level, reason, Instant::now());
    }

    /// Whether the paced ticks wait for the dice moments of the last tick's rolls now; logs when
    /// the wait ends.
    pub(super) fn holds_dice(&self) -> bool {
        let poll = self
            .dice_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .poll(Instant::now());
        if poll == DicePoll::Resumed {
            record(format!("BATTLE dice hold resumed level={}", self.level));
        }
        poll == DicePoll::Held
    }

    pub(super) fn clear_dice_hold(&self) {
        self.dice_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// Holds the paced ticks for the dice moments of the rolls in `snapshot`, returning the held
    /// duration in milliseconds (`0` when no new dice hold started).
    pub(super) async fn hold_for_dice_with(&self, snapshot: Arc<BattleSnapshot>) -> u32 {
        let dice = Arc::clone(&self.dice);
        let Ok(rolls) = tokio::task::spawn_blocking(move || {
            dice.rolls(&snapshot.feed, &|id: &str| id.to_owned(), &|_: &str| None)
        })
        .await
        else {
            return 0;
        };
        let held = self
            .dice_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .note(&rolls, Instant::now());
        if let Some((count, ms)) = held {
            record(format!(
                "BATTLE dice hold level={} rolls={count} ms={ms}",
                self.level
            ));
            ms
        } else {
            0
        }
    }

    /// Whether the paced ticks wait for the modelled figures' walks and actions now; logs when
    /// the wait ends.
    pub(super) fn holds_moves(&self) -> bool {
        let poll = self.move_hold_now().poll(Instant::now());
        if poll == DicePoll::Resumed {
            record(format!("BATTLE move hold resumed level={}", self.level));
        }
        poll == DicePoll::Held
    }

    pub(super) fn clear_move_hold(&self) {
        self.move_hold_now().clear();
    }

    fn move_hold_now(&self) -> std::sync::MutexGuard<'_, MoveHold> {
        self.move_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Holds the paced ticks for the walks and actions of the modelled figures in the events the
    /// tick just played (`crate::models::MoveHold`), skipping redundant stationary (`squares == 0`)
    /// holds when `dice_hold_ms > 0` already holds for the attack roll.
    pub(super) fn hold_for_moves_with(&self, snapshot: &BattleSnapshot, dice_hold_ms: u32) {
        let Some(timing) = self
            .model_timing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        else {
            return;
        };
        let context = TimingContext {
            level: &self.level,
            visuals: &self.visuals,
            custom_models: self.custom_models.as_deref(),
        };
        let held = self.move_hold_now().note_with_context(
            &timing,
            snapshot,
            Some(&context),
            dice_hold_ms,
            Instant::now(),
        );
        if let Some(acting) = held {
            record(format!(
                "BATTLE move hold level={} who={} squares={} ms={}",
                self.level, acting.who, acting.squares, acting.ms
            ));
        }
    }

    /// Whether the paced ticks wait for the opening now.
    pub fn holds_opening(&self) -> bool {
        self.opening_clock().holds(&self.level, Instant::now())
    }

    pub(super) fn opening_poll(&self) -> DicePoll {
        self.opening_clock().poll(&self.level, Instant::now())
    }

    /// The opening the battle holds for now, for the page; its throw lasts as long as the
    /// initiative dice moments among `rolls` (`crate::dice`), when there are any.
    pub fn opening(
        &self,
        rolls: &[df_battlefield::dice_roll::RollView],
    ) -> Option<df_battlefield::intro::OpeningView> {
        let throw_ms: u32 = rolls
            .iter()
            .filter(|roll| roll.kind == df_battlefield::dice_roll::RollKind::Initiative)
            .map(|roll| roll.moment_ms)
            .sum();
        let mut clock = self.opening_clock();
        clock.measure_throw(&self.level, throw_ms);
        clock.view(&self.level, Instant::now())
    }

    /// A page's report of `part` of opening `number` (`crate::intro::take_page_reports`).
    pub fn opening_report(&self, number: u64, part: &str) {
        self.opening_clock()
            .page_report(&self.level, number, part, Instant::now());
        self.notify();
    }

    /// The newest rolls of `snapshot`'s feed with their dice thrown, named as `view` names its
    /// combatants (`crate::dice`); none when the throws' task stopped.
    pub async fn dice_rolls(&self, snapshot: &BattleSnapshot, view: &BattleView) -> Vec<RollView> {
        let feed = snapshot.feed.clone();
        let names: BTreeMap<String, String> = view
            .combatants
            .iter()
            .map(|combatant| (combatant.id.clone(), combatant.name.clone()))
            .collect();
        let maxima = dice_maxima(&view.combatants);
        let dice = Arc::clone(&self.dice);
        tokio::task::spawn_blocking(move || {
            let name_of = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.to_owned());
            let maximum_of = |id: &str| maxima.get(id).copied();
            dice.rolls(&feed, &name_of, &maximum_of)
        })
        .await
        .unwrap_or_else(|_| {
            record(format!("BATTLE dice task_stopped level={}", self.level));
            Vec::new()
        })
    }

    /// Same as [`Self::dice_rolls`], sharing an `Arc<BattleSnapshot>` to avoid cloning `feed`.
    pub(crate) async fn dice_rolls_shared(
        &self,
        snapshot: Arc<BattleSnapshot>,
        view: &BattleView,
    ) -> Vec<RollView> {
        let names: BTreeMap<String, String> = view
            .combatants
            .iter()
            .map(|combatant| (combatant.id.clone(), combatant.name.clone()))
            .collect();
        let maxima = dice_maxima(&view.combatants);
        let dice = Arc::clone(&self.dice);
        tokio::task::spawn_blocking(move || {
            let name_of = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.to_owned());
            let maximum_of = |id: &str| maxima.get(id).copied();
            dice.rolls(&snapshot.feed, &name_of, &maximum_of)
        })
        .await
        .unwrap_or_else(|_| {
            record(format!("BATTLE dice task_stopped level={}", self.level));
            Vec::new()
        })
    }

    fn opening_clock(&self) -> std::sync::MutexGuard<'_, OpeningClock> {
        self.opening
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Shows the opening `runtime`'s battle is at now on `clock` (none when it is not at its start or
/// cannot be read), holding the paced ticks for it.
pub(super) fn show_opening_of(clock: &Mutex<OpeningClock>, level: &str, runtime: &BattleRuntime) {
    let opening = runtime
        .snapshot()
        .ok()
        .and_then(|snapshot| opening_of(&snapshot));
    clock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .show(level, opening, Instant::now());
}
