//! Explicit lifecycle state machine and guarded 6× real-time background ticker for the
//! authoritative world clock (`1h game = 10m real`).

use std::sync::Arc;

use super::{NarrativeDirector, story_spine};
use crate::state::AppState;

/// Explicit lifecycle state machine for the real-time 6× world clock (`1h game = 10m real`).
/// Prevents the clock or town dossier generation from ever firing on the Start screen or Lobby.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum WorldClockPhase {
    /// Start screen, character creation, or Session Lobby — clock is frozen.
    #[default]
    Idle,
    /// Active roleplay phase — clock ticks at 1 in-game hour per 10 real-time minutes.
    Running { last_real_ms: u64 },
    /// Explicitly paused — resuming re-anchors `last_real_ms` so paused time never jumps.
    #[allow(dead_code)]
    Paused,
}

impl WorldClockPhase {
    #[must_use]
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running { .. } => "running",
            Self::Paused => "paused",
        }
    }

    #[must_use]
    pub(crate) const fn is_running(self) -> bool {
        matches!(self, Self::Running { .. })
    }
}

fn current_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl NarrativeDirector {
    /// Transitions the world clock state machine into `Running` (only called on live roleplay
    /// entry or resume). Re-anchors `last_real_ms` so Start/Lobby/Paused time never jumps forward.
    pub(crate) fn start_world_clock(&self) {
        let now_ms = current_epoch_ms();
        let mut inner = self.lock();
        if !inner.world_clock_phase.is_running() {
            inner.world_clock_phase = WorldClockPhase::Running {
                last_real_ms: now_ms,
            };
        }
    }

    /// Resets the world clock state machine to `Idle` (Start screen / Session Lobby).
    #[allow(dead_code, reason = "state machine lifecycle transition")]
    pub(crate) fn reset_world_clock(&self) {
        self.lock().world_clock_phase = WorldClockPhase::Idle;
    }

    /// Updates the dynamic world-clock time-dilation mode (`"heavy_interaction"` = 30m/hr,
    /// `"high_pace"` = 15m/hr) consumed by `clock_policy.lua` (`BL-33`).
    pub(crate) fn set_clock_pace_mode(&self, mode: &str) {
        self.lock().clock_pace_mode = Some(mode.to_owned());
    }

    /// Returns the current [`WorldClockPhase`] of the world clock state machine.
    #[must_use]
    pub(crate) fn world_clock_phase(&self) -> WorldClockPhase {
        self.lock().world_clock_phase
    }

    /// Advances `story_spine.world_clock` by real-time elapsed since the last tick, querying Lua's
    /// `clock_policy.lua` (`game_minutes_per_real_minute`, clamped to `>= 500` real ms per game
    /// minute) and falling back to **1 in-game hour per 10 real-time minutes** (`10_000` real ms
    /// = 1 in-game minute) when Lua is disabled or returns an invalid rate.
    /// Returns `(minutes_advanced, period_changed)`. Strictly no-ops unless [`WorldClockPhase::Running`].
    pub(crate) fn tick_world_clock_realtime(&self) -> (u32, bool) {
        const REAL_MS_PER_GAME_MINUTE: u64 = 10_000;
        const MIN_REAL_MS_PER_GAME_MINUTE: u64 = 500;

        let policy_input = {
            let inner = self.lock();
            if !inner.world_clock_phase.is_running() {
                return (0, false);
            }
            let clock = &inner.story_spine.world_clock;
            df_roleplay_script::WorldClockPolicyInput {
                hour: clock.hour % 24,
                minute: clock.minute % 60,
                period: clock.period.key().to_owned(),
                weather: clock.weather.clone(),
                role: None,
                pace_mode: inner.clock_pace_mode.clone(),
            }
        };

        let real_ms_per_game_minute = self
            .lua_runtime()
            .eval_world_clock_policy(&policy_input)
            .map(|policy| policy.game_minutes_per_real_minute)
            .filter(|rate| rate.is_finite() && *rate > 0.0)
            .and_then(|rate| {
                let raw_ms = 60_000.0 / rate;
                (raw_ms.is_finite() && raw_ms > 0.0)
                    .then(|| (raw_ms.round() as u64).max(MIN_REAL_MS_PER_GAME_MINUTE))
            })
            .unwrap_or(REAL_MS_PER_GAME_MINUTE);

        let now_ms = current_epoch_ms();
        let mut inner = self.lock();
        let WorldClockPhase::Running { last_real_ms } = inner.world_clock_phase else {
            return (0, false);
        };
        let elapsed_ms = now_ms.saturating_sub(last_real_ms);
        let game_minutes = elapsed_ms / real_ms_per_game_minute;
        if game_minutes == 0 {
            return (0, false);
        }
        let clamped = u16::try_from(game_minutes).unwrap_or(u16::MAX);
        inner.world_clock_phase = WorldClockPhase::Running {
            last_real_ms: last_real_ms
                .saturating_add(game_minutes.saturating_mul(real_ms_per_game_minute)),
        };
        let period_changed = inner.story_spine.world_clock.advance(clamped, None);
        (u32::from(clamped), period_changed)
    }

    /// Spawns (once) the background real-time world-clock ticker (10s real = 1m game, 6× dilation).
    /// While [`WorldClockPhase::Running`], advances the clock automatically, refreshes the live TV
    /// clock badge, and notifies the Lua director whenever a time-of-day period boundary crosses.
    pub(crate) fn ensure_world_clock_ticker(&self, app: Arc<AppState>) {
        let mut inner = self.lock();
        if inner
            .world_clock_ticker_task
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
        {
            return;
        }
        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(10));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                if !app.narrative().world_clock_phase().is_running() {
                    continue;
                }
                let (advanced, period_changed) = app.narrative().tick_world_clock_realtime();
                if advanced > 0 {
                    let clock = app.narrative().spine_snapshot().world_clock;
                    let pace_mode = app
                        .narrative()
                        .lock()
                        .clock_pace_mode
                        .clone()
                        .unwrap_or_else(|| "normal".to_owned());
                    story_spine::set_world_clock_badge(&app, Some(&clock));
                    app.record_line(format!(
                        "NARRATIVE world_clock_tick day={} time={} period={} pace={pace_mode}",
                        clock.day.max(1),
                        clock.clock_display(),
                        clock.period.key(),
                    ));
                    if period_changed {
                        let minute_of_day =
                            u64::from(clock.hour % 24) * 60 + u64::from(clock.minute % 60);
                        app.record_line(format!(
                            "NARRATIVE world_clock_realtime_tick day={} time={} period={} advanced_mins={} period_changed=true",
                            clock.day.max(1),
                            clock.clock_display(),
                            clock.period.key(),
                            advanced,
                        ));
                        let _ = app.narrative().lua_runtime().run_director_hook(
                            Some(app.as_ref()),
                            df_roleplay_script::DirectorHookKind::ClockTick,
                            &df_roleplay_script::DirectorHookInput {
                                location_id: String::new(),
                                pov_id: String::new(),
                                turn_index: 0,
                                world_minute: minute_of_day,
                                payload: serde_json::json!({
                                    "day": clock.day.max(1),
                                    "clock": clock.clock_display(),
                                    "period": clock.period.key(),
                                    "weather": clock.weather,
                                }),
                            },
                        );
                    }
                }
            }
        });
        inner.world_clock_ticker_task = Some(handle);
    }
}
