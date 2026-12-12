//! Pure in-world living clock, time-of-day periods, NPC schedule slots, and `df-world` bridge.
//!
//! No wall-clock reads occur here: time advances exclusively via deterministic in-world minutes
//! and translates cleanly into `df_model::checkpoint::LogicalTime` (1 tick per logical second).

use serde::{Deserialize, Serialize};

use df_knowledge::memory::EntityId;
use df_model::checkpoint::LogicalTime;
use df_world::DueSelectionLimits;

use super::world_charter::FiredPortent;

pub const MINUTES_PER_HOUR: u32 = 60;
pub const HOURS_PER_DAY: u32 = 24;
pub const MINUTES_PER_DAY: u32 = MINUTES_PER_HOUR * HOURS_PER_DAY;
pub const SECONDS_PER_MINUTE: u64 = 60;
pub const LONG_REST_MINUTES: u32 = 360;

/// Coarse time-of-day band driving NPC schedules, lighting cues, and world pacing.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DayPeriod {
    Dawn,
    #[default]
    Morning,
    Midday,
    Afternoon,
    Dusk,
    Evening,
    Night,
    LateNight,
}

impl DayPeriod {
    pub const ALL: [Self; 8] = [
        Self::Dawn,
        Self::Morning,
        Self::Midday,
        Self::Afternoon,
        Self::Dusk,
        Self::Evening,
        Self::Night,
        Self::LateNight,
    ];

    /// Closed schema key matching the serde wire name.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Dawn => "dawn",
            Self::Morning => "morning",
            Self::Midday => "midday",
            Self::Afternoon => "afternoon",
            Self::Dusk => "dusk",
            Self::Evening => "evening",
            Self::Night => "night",
            Self::LateNight => "late_night",
        }
    }

    /// Parses a [`DayPeriod`] from its closed schema key.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        let normalized = key.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|variant| variant.key() == normalized)
    }

    /// Maps an hour of the 24-hour day (modulo 24) to its [`DayPeriod`].
    #[must_use]
    pub const fn from_hour(hour: u8) -> Self {
        match hour % 24 {
            5..=6 => Self::Dawn,
            7..=10 => Self::Morning,
            11..=13 => Self::Midday,
            14..=16 => Self::Afternoon,
            17..=18 => Self::Dusk,
            19..=21 => Self::Evening,
            22..=23 => Self::Night,
            _ => Self::LateNight,
        }
    }

    /// Plain readable phrase for scene-plate lighting lines.
    #[must_use]
    pub const fn readable_name(self) -> &'static str {
        match self {
            Self::Dawn => "dawn",
            Self::Morning => "morning",
            Self::Midday => "midday",
            Self::Afternoon => "afternoon",
            Self::Dusk => "dusk",
            Self::Evening => "evening",
            Self::Night => "night",
            Self::LateNight => "late night",
        }
    }
}

/// Deterministic in-world calendar clock and current weather.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldClock {
    /// One-based in-world day counter (`>= 1`).
    pub day: u32,
    /// Hour of day (`0..=23`).
    pub hour: u8,
    /// Minute of hour (`0..=59`).
    pub minute: u8,
    /// Current regional weather phrase (e.g. `"light rain"`, `"salt fog"`).
    pub weather: String,
}

impl Default for WorldClock {
    fn default() -> Self {
        Self {
            day: 1,
            hour: 8,
            minute: 0,
            weather: "clear".to_owned(),
        }
    }
}

impl WorldClock {
    /// Constructs a normalized [`WorldClock`], clamping `day >= 1` and wrapping hour/minute.
    #[must_use]
    pub fn new(day: u32, hour: u8, minute: u8, weather: impl Into<String>) -> Self {
        let raw_weather = weather.into();
        let trimmed = raw_weather.trim();
        Self {
            day: day.max(1),
            hour: hour % 24,
            minute: minute % 60,
            weather: if trimmed.is_empty() {
                "clear".to_owned()
            } else {
                trimmed.to_owned()
            },
        }
    }

    /// Current coarse [`DayPeriod`] derived from [`WorldClock::hour`].
    #[must_use]
    pub const fn period(&self) -> DayPeriod {
        DayPeriod::from_hour(self.hour)
    }

    /// Elapsed in-world minutes since Day 1, 00:00.
    #[must_use]
    pub fn total_minutes(&self) -> u64 {
        let zero_based_day = u64::from(self.day.saturating_sub(1));
        zero_based_day
            .saturating_mul(u64::from(MINUTES_PER_DAY))
            .saturating_add(u64::from(self.hour % 24) * u64::from(MINUTES_PER_HOUR))
            .saturating_add(u64::from(self.minute % 60))
    }

    /// Converts in-world elapsed minutes into `df-world` logical ticks (1 tick = 1 logical second).
    #[must_use]
    pub fn to_logical_ticks(&self) -> u64 {
        self.total_minutes().saturating_mul(SECONDS_PER_MINUTE)
    }

    /// Builds a [`LogicalTime`] matching `df-world`'s 1-tick-per-second schedule representation.
    #[must_use]
    pub fn to_logical_time(&self) -> LogicalTime {
        LogicalTime {
            ticks: self.to_logical_ticks(),
            ticks_per_second: 1,
        }
    }

    /// Default conservative [`DueSelectionLimits`] sized for narrative world-clock bridges.
    #[must_use]
    pub const fn default_due_selection_limits() -> DueSelectionLimits {
        DueSelectionLimits {
            queue_events: 512,
            selected_events: 64,
            output_bytes: 256 * 1024,
        }
    }

    /// Advances the clock by `minutes` and optionally applies a new weather description.
    pub fn advance(&mut self, minutes: u32, weather: Option<String>) -> ClockAdvance {
        let previous_day = self.day.max(1);
        let previous_period = self.period();
        let previous_total_min = self.total_minutes();
        let previous_weather = self.weather.clone();

        let new_total_min = previous_total_min.saturating_add(u64::from(minutes));
        let day_offset = new_total_min / u64::from(MINUTES_PER_DAY);
        let minutes_into_day = (new_total_min % u64::from(MINUTES_PER_DAY)) as u32;
        let new_day = u32::try_from(day_offset)
            .unwrap_or(u32::MAX - 1)
            .saturating_add(1);
        let new_hour = (minutes_into_day / MINUTES_PER_HOUR) as u8;
        let new_minute = (minutes_into_day % MINUTES_PER_HOUR) as u8;

        self.day = new_day;
        self.hour = new_hour;
        self.minute = new_minute;

        let mut weather_changed = false;
        if let Some(next_weather) = weather {
            let trimmed = next_weather.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case(&previous_weather) {
                self.weather = trimmed.to_owned();
                weather_changed = true;
            }
        }

        let new_period = self.period();
        ClockAdvance {
            minutes_elapsed: minutes,
            previous_total_min,
            new_total_min,
            previous_period,
            new_period,
            period_changed: new_period != previous_period,
            days_elapsed: self.day.saturating_sub(previous_day),
            weather_changed,
            weather: self.weather.clone(),
        }
    }

    /// Formats a concise lighting and weather line for scene plates and director briefs.
    #[must_use]
    pub fn plate_time_weather_line(&self) -> String {
        let weather = if self.weather.trim().is_empty() {
            "clear"
        } else {
            self.weather.trim()
        };
        format!(
            "Day {}, {:02}:{:02} ({}) - {}",
            self.day.max(1),
            self.hour % 24,
            self.minute % 60,
            self.period().readable_name(),
            weather,
        )
    }
}

/// Summary of one deterministic [`WorldClock::advance`] step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockAdvance {
    pub minutes_elapsed: u32,
    pub previous_total_min: u64,
    pub new_total_min: u64,
    pub previous_period: DayPeriod,
    pub new_period: DayPeriod,
    pub period_changed: bool,
    pub days_elapsed: u32,
    pub weather_changed: bool,
    pub weather: String,
}

/// Recurring time-of-day location routine for an off-screen NPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NpcScheduleSlot {
    pub npc_id: EntityId,
    pub period: DayPeriod,
    pub place_id: EntityId,
    #[serde(default)]
    pub activity: String,
}

/// One off-screen NPC movement committed during a world-clock tick.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NpcScheduleMove {
    pub npc_id: EntityId,
    #[serde(default)]
    pub from_place_id: Option<EntityId>,
    pub to_place_id: EntityId,
    pub period: DayPeriod,
    #[serde(default)]
    pub activity: String,
}

/// Aggregated result of advancing in-world time across clock, NPC schedules, and Fronts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldTickOutcome {
    pub advance: ClockAdvance,
    pub moved_npcs: Vec<NpcScheduleMove>,
    pub fired_portents: Vec<FiredPortent>,
    pub due_prompt_cues: Vec<String>,
}
