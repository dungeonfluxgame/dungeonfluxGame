//! Authoritative in-world clock (`WorldClock`), compact `WorldTimestamp`, and deterministic
//! 8-band `DayPeriod` lighting/circadian cues.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::text_util::{trimmed_non_empty, truncate_chars};

/// Maximum in-world minutes one turn may advance (8-hour SRD 5.2.1 Long Rest ceiling).
pub(crate) const MAXIMUM_TIME_ADVANCE_MINUTES: u16 = 480;
/// Maximum weather description length in Unicode scalar values.
pub(crate) const MAXIMUM_WEATHER_CHARS: usize = 80;

/// Closed 8-band time-of-day period derived deterministically from `WorldClock::hour`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DayPeriod {
    Dawn,
    #[default]
    Morning,
    Midday,
    Afternoon,
    Dusk,
    Evening,
    Night,
    Midnight,
}

impl DayPeriod {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 8] = [
        Self::Dawn,
        Self::Morning,
        Self::Midday,
        Self::Afternoon,
        Self::Dusk,
        Self::Evening,
        Self::Night,
        Self::Midnight,
    ];

    /// Maps an hour (`0..=23`, modulo 24) to its deterministic [`DayPeriod`].
    #[must_use]
    pub(crate) const fn from_hour(hour: u8) -> Self {
        match hour % 24 {
            5..=6 => Self::Dawn,
            7..=11 => Self::Morning,
            12..=13 => Self::Midday,
            14..=16 => Self::Afternoon,
            17..=19 => Self::Dusk,
            20..=21 => Self::Evening,
            0 => Self::Midnight,
            _ => Self::Night,
        }
    }

    #[must_use]
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Dawn => "dawn",
            Self::Morning => "morning",
            Self::Midday => "midday",
            Self::Afternoon => "afternoon",
            Self::Dusk => "dusk",
            Self::Evening => "evening",
            Self::Night => "night",
            Self::Midnight => "midnight",
        }
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|period| period.key() == key)
    }

    /// Natural lighting directive injected into `scene_plate.rs` for outdoor or windowed spaces.
    #[must_use]
    pub(crate) const fn plate_lighting_cue(self) -> &'static str {
        match self {
            Self::Dawn => {
                "early dawn pale blue-gold horizon light, long cool shadows, lingering dew"
            }
            Self::Morning => "crisp morning sunlight at a low angle, cool clear air",
            Self::Midday => "bright high overhead daylight, short crisp shadows",
            Self::Afternoon => "warm slanted afternoon sunlight, rich amber highlights",
            Self::Dusk => "low golden-crimson twilight dusk, street lanterns just being lit",
            Self::Evening => {
                "deep indigo evening twilight, warm oil-lantern and hearth glow dominating"
            }
            Self::Night => {
                "dark night sky outside, dim moonlight with localized warm torch and lantern pools"
            }
            Self::Midnight => {
                "pitch-dark midnight outside, stark shadow and flickering lantern light only"
            }
        }
    }

    /// Maps in-world time to `EncounterSpec.lighting` (`sunlight | dim | darkness`) for outdoor
    /// or windowed 3D battlefields.
    #[cfg(test)]
    #[must_use]
    pub(crate) const fn outdoor_battle_lighting(self) -> &'static str {
        match self {
            Self::Morning | Self::Midday | Self::Afternoon => "sunlight",
            Self::Dawn | Self::Dusk | Self::Evening => "dim",
            Self::Night | Self::Midnight => "darkness",
        }
    }

    /// Title-cased period label for the TV world-clock badge.
    #[must_use]
    pub(super) const fn title(self) -> &'static str {
        match self {
            Self::Dawn => "Dawn",
            Self::Morning => "Morning",
            Self::Midday => "Midday",
            Self::Afternoon => "Afternoon",
            Self::Dusk => "Dusk",
            Self::Evening => "Evening",
            Self::Night => "Night",
            Self::Midnight => "Midnight",
        }
    }

    /// Sky hex color for the TV world-clock badge.
    #[must_use]
    pub(super) const fn badge_sky_color(self) -> &'static str {
        match self {
            Self::Dawn => "#a8706a",
            Self::Morning | Self::Midday | Self::Afternoon => "#5b7fae",
            Self::Dusk | Self::Evening => "#7a3f3a",
            Self::Night | Self::Midnight => "#141c36",
        }
    }
}

/// Compact immutable in-world timestamp stamped onto every `ActionRecord` and character sighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct WorldTimestamp {
    pub(crate) day: u32,
    pub(crate) hour: u8,
    pub(crate) minute: u8,
}

impl WorldTimestamp {
    /// Formats as `"Day N HH:MM"`.
    #[must_use]
    pub(crate) fn format_compact(self) -> String {
        format!(
            "Day {} {:02}:{:02}",
            self.day.max(1),
            self.hour % 24,
            self.minute % 60
        )
    }

    /// Absolute elapsed minutes since Day 1 00:00.
    #[must_use]
    pub(crate) fn total_minutes(self) -> u64 {
        let zero_based_day = u64::from(self.day.max(1).saturating_sub(1));
        zero_based_day
            .saturating_mul(1_440)
            .saturating_add(u64::from(self.hour % 24) * 60)
            .saturating_add(u64::from(self.minute % 60))
    }

    /// Signed absolute minutes since Day 1 00:00 for dwell/remaining delta arithmetic.
    #[must_use]
    pub(super) fn abs_minutes(self) -> i64 {
        i64::try_from(self.total_minutes()).unwrap_or(i64::MAX)
    }

    /// Returns a new [`WorldTimestamp`] advanced by `minutes`, rolling over hours and days
    /// deterministically.
    #[allow(dead_code, reason = "used by pre-warmer and tests")]
    #[must_use]
    pub(crate) fn plus_minutes(self, minutes: u32) -> Self {
        let base_day = self.day.max(1);
        let total_minutes =
            u64::from(self.hour % 24) * 60 + u64::from(self.minute % 60) + u64::from(minutes);
        let added_days = u32::try_from(total_minutes / 1_440).unwrap_or(u32::MAX);
        let rem = total_minutes % 1_440;
        Self {
            day: base_day.saturating_add(added_days),
            hour: u8::try_from(rem / 60).unwrap_or(0),
            minute: u8::try_from(rem % 60).unwrap_or(0),
        }
    }
}

/// Authoritative in-world clock persisted in `<players_dir>/story-spine.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct WorldClock {
    pub(crate) day: u32,
    pub(crate) hour: u8,
    pub(crate) minute: u8,
    pub(crate) period: DayPeriod,
    pub(crate) weather: String,
}

impl Default for WorldClock {
    /// Matches Free Roam's Lantern Crossroads dawn-mist opening.
    fn default() -> Self {
        Self {
            day: 1,
            hour: 7,
            minute: 30,
            period: DayPeriod::Morning,
            weather: "cool morning mist".to_owned(),
        }
    }
}

impl WorldClock {
    /// Compact immutable snapshot of the current day, hour, and minute.
    #[must_use]
    pub(crate) fn timestamp(&self) -> WorldTimestamp {
        WorldTimestamp {
            day: self.day.max(1),
            hour: self.hour % 24,
            minute: self.minute % 60,
        }
    }

    /// Returns absolute elapsed minutes since Day 1 00:00 (matching `df_narrative::engine::WorldClock`).
    #[must_use]
    pub(crate) fn total_minutes(&self) -> u64 {
        self.timestamp().total_minutes()
    }

    /// Formats `HH:MM` clock display.
    #[must_use]
    pub(crate) fn clock_display(&self) -> String {
        format!("{:02}:{:02}", self.hour % 24, self.minute % 60)
    }

    /// Formats the public lighting & weather line injected into scene-plate prompts.
    #[must_use]
    pub(crate) fn plate_time_weather_line(&self) -> String {
        let weather = if self.weather.trim().is_empty() {
            "clear air"
        } else {
            self.weather.trim()
        };
        format!(
            "Time & weather: Day {}, {} ({}), {} — {}.",
            self.day.max(1),
            self.clock_display(),
            self.period.key(),
            weather,
            self.period.plate_lighting_cue()
        )
    }

    /// Updates `self.weather` when `weather_update` is non-empty, clamped to [`MAXIMUM_WEATHER_CHARS`].
    fn apply_weather_update(&mut self, weather_update: Option<&str>) {
        if let Some(weather) = trimmed_non_empty(weather_update) {
            self.weather = truncate_chars(weather, MAXIMUM_WEATHER_CHARS);
        }
    }

    /// Sets an exact clock time (`hour:minute`) for explicit `/admin` directives, advancing the day
    /// if the target time is earlier than the current time of day. Returns `(period_changed, actual_delta_mins)`.
    pub(crate) fn set_clock(
        &mut self,
        hour: u8,
        minute: u8,
        weather_update: Option<&str>,
    ) -> (bool, u16) {
        let prev_day = self.day.max(1);
        let prev_period = self.period;
        let cur_mins = u32::from(self.hour % 24) * 60 + u32::from(self.minute % 60);
        let target_hour = hour.min(23);
        let target_min = minute.min(59);
        let target_mins = u32::from(target_hour) * 60 + u32::from(target_min);
        let delta = if target_mins < cur_mins {
            self.day = prev_day.saturating_add(1);
            (1_440 - cur_mins) + target_mins
        } else {
            self.day = prev_day;
            target_mins - cur_mins
        };
        self.hour = target_hour;
        self.minute = target_min;
        self.period = DayPeriod::from_hour(self.hour);
        self.apply_weather_update(weather_update);
        (
            self.day != prev_day || self.period != prev_period,
            u16::try_from(delta).unwrap_or(u16::MAX),
        )
    }

    /// Deterministically advances the clock by `minutes` (clamped to `0..=480`) and recomputes
    /// `period`. Returns `true` when `day` or `period` changed (signaling plate lighting refresh).
    pub(crate) fn advance(&mut self, minutes: u16, weather_update: Option<&str>) -> bool {
        let clamped = u32::from(minutes.min(MAXIMUM_TIME_ADVANCE_MINUTES));
        let prev_day = self.day.max(1);
        let prev_period = self.period;
        let total_minutes = u32::from(self.hour % 24) * 60 + u32::from(self.minute % 60) + clamped;
        let added_days = total_minutes / 1_440;
        let rem = total_minutes % 1_440;
        self.day = prev_day.saturating_add(added_days);
        self.hour = u8::try_from(rem / 60).unwrap_or(0);
        self.minute = u8::try_from(rem % 60).unwrap_or(0);
        self.period = DayPeriod::from_hour(self.hour);
        self.apply_weather_update(weather_update);
        self.day != prev_day || self.period != prev_period
    }

    /// Returns the circadian energy, baseline feeling, and Storyteller cue for the current period.
    #[must_use]
    pub(crate) fn npc_time_of_day_feeling_json(&self) -> Value {
        let (energy, feeling, cue) = match self.period {
            DayPeriod::Dawn => (
                "waking",
                "groggy, quiet, shaking off sleep over early chores",
                "NPCs are just waking: voices are softer, movements unhurried, and some are still opening shutters or brewing tea.",
            ),
            DayPeriod::Morning => (
                "fresh",
                "alert, brisk, focused on morning trade and tasks",
                "NPCs are crisp, alert, and busy with morning deliveries, errands, and opening routines.",
            ),
            DayPeriod::Midday => (
                "peak",
                "active, bustling, direct in the midday rush",
                "NPCs are at peak energy, direct and lively amidst midday crowds.",
            ),
            DayPeriod::Afternoon => (
                "steady",
                "warm, settled into routine, starting to feel the long shift",
                "NPCs are steady and pragmatic, though the afternoon shift is starting to show in their shoulders.",
            ),
            DayPeriod::Dusk => (
                "weary",
                "fatigued and watchful as lanterns are lit",
                "NPCs are tired and watchful as shadows lengthen, ready to bolt doors or head for a warm hearth.",
            ),
            DayPeriod::Evening => (
                "winding_down",
                "tired, weary after a long day, eager to close up and rest",
                "NPCs are visibly tired in the evening: yawning, wiping down counters, packing stalls, and less patient with long detours.",
            ),
            DayPeriod::Night | DayPeriod::Midnight => (
                "exhausted_or_guarded",
                "drowsy, hushed, reluctant to be disturbed or tense in the dark",
                "NPCs still awake at night are either drowsy and curt at being woken, or tense and guarded in the lamplight.",
            ),
        };
        json!({
            "period": self.period.key(),
            "energy": energy,
            "baseline_feeling": feeling,
            "storyteller_cue": cue,
        })
    }

    /// Returns a role-adjusted time-of-day feeling summary for one NPC schedule entry.
    #[must_use]
    pub(crate) fn npc_feeling_for_role(&self, role: &str) -> &'static str {
        let is_vigilant_role = matches!(role, "antagonist" | "boss" | "guard" | "rival");
        match self.period {
            DayPeriod::Dawn => "groggy, just starting the day",
            DayPeriod::Morning => "alert, brisk, focused on morning duties",
            DayPeriod::Midday => "energetic, busy in the midday pace",
            DayPeriod::Afternoon => "steady, slightly worn from the day's work",
            DayPeriod::Dusk => {
                if is_vigilant_role {
                    "watchful, composed as dusk settles"
                } else {
                    "tired, glancing toward home as lanterns come on"
                }
            }
            DayPeriod::Evening => {
                if is_vigilant_role {
                    "composed and calculating while locals wind down"
                } else {
                    "visibly tired after a long day, ready to close up and rest"
                }
            }
            DayPeriod::Night | DayPeriod::Midnight => {
                if is_vigilant_role {
                    "alert, guarded, operating quietly in the dark"
                } else {
                    "drowsy, hushed, irritable if kept awake"
                }
            }
        }
    }

    /// Builds the public JSON object shared with Pass 1 and Pass 2 prompts.
    #[must_use]
    pub(crate) fn to_public_json(&self) -> Value {
        json!({
            "day": self.day.max(1),
            "clock": self.clock_display(),
            "period": self.period.key(),
            "weather": self.weather,
            "time_dilation": "1 in-game hour = 10 real-time minutes (6x realtime)",
            "npc_time_of_day_mood": self.npc_time_of_day_feeling_json(),
        })
    }
}
