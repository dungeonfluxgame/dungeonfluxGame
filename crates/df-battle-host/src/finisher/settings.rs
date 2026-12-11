//! The finisher's settings, read from the variables the binary passes in
//! (planning/battle-finisher.md lists each). Off by default. The live provider needs
//! `DF_BATTLE_FINISHER=fal`, a spend cap and a fal key; without any of them the finisher stays
//! off. A malformed value keeps its default and is named in a `BATTLE finisher setting_invalid`
//! line.
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use df_battlefield::finisher::Drama;

/// `off`, `fake` or `fal`: which video the finisher asks for clips (default `off`).
pub const FINISHER_VARIABLE: &str = "DF_BATTLE_FINISHER";
/// Finisher quality tier: `good` (HappyWan), `best` (Seedance 2.5), or `backup` (Wan 3.0);
/// defaults to `good`.
pub const TIER_VARIABLE: &str = "DF_BATTLE_FINISHER_TIER";
/// Explicit primary fal endpoint override; when unset, [`TIER_VARIABLE`] selects from the ladder.
pub const MODEL_VARIABLE: &str = "DF_BATTLE_FINISHER_MODEL";
/// Override for the `good` ladder slot (default [`df_providers::HAPPY_WAN_REFERENCE_TO_VIDEO`]).
pub const GOOD_MODEL_VARIABLE: &str = "DF_BATTLE_FINISHER_GOOD_MODEL";
/// Override for the `best` ladder slot (default [`df_providers::SEEDANCE_25_REFERENCE_TO_VIDEO`]).
pub const BEST_MODEL_VARIABLE: &str = "DF_BATTLE_FINISHER_BEST_MODEL";
/// Override for the `backup` fallback slot (default [`df_providers::WAN_3_REFERENCE_TO_VIDEO`]).
pub const BACKUP_MODEL_VARIABLE: &str = "DF_BATTLE_FINISHER_BACKUP_MODEL";
/// The clip's output resolution tier: `480p`, `720p` or `1080p` (default `480p` for dev).
pub const RESOLUTION_VARIABLE: &str = "DF_BATTLE_FINISHER_RESOLUTION";
/// The clip's length in whole seconds, 2 to 45 (default 4).
pub const SECONDS_VARIABLE: &str = "DF_BATTLE_FINISHER_SECONDS";
/// Most clips asked for in one battle (default 1).
pub const PER_BATTLE_VARIABLE: &str = "DF_BATTLE_FINISHER_PER_BATTLE";
/// Most clips asked for in any hour (default 2).
pub const PER_HOUR_VARIABLE: &str = "DF_BATTLE_FINISHER_PER_HOUR";
/// The most the ledger may ever record as spent, in US dollars (`2.00`); required for `fal`.
pub const SPEND_CAP_VARIABLE: &str = "DF_BATTLE_FINISHER_SPEND_CAP_USD";
/// The estimated price of one second of clip, in US dollars (default derived from model and
/// resolution; `0.05` list / `0.025` promo for HappyWan at 480p).
pub const USD_PER_SECOND_VARIABLE: &str = "DF_BATTLE_FINISHER_USD_PER_SECOND";
/// The least dramatic kill that gets a clip: `killing_blow`, `critical`, `boss` or `last_foe`
/// (default `critical`).
pub const LEAST_DRAMA_VARIABLE: &str = "DF_BATTLE_FINISHER_LEAST_DRAMA";
/// The whole call's deadline in seconds (default 300).
pub const DEADLINE_S_VARIABLE: &str = "DF_BATTLE_FINISHER_DEADLINE_S";
/// The fake's pretend generation time in milliseconds (default 4000).
pub const FAKE_DELAY_MS_VARIABLE: &str = "DF_BATTLE_FINISHER_FAKE_DELAY_MS";
/// The ledger file (default `artifacts/battle/finisher-ledger.json`).
pub const LEDGER_VARIABLE: &str = "DF_BATTLE_FINISHER_LEDGER";
/// The clip cache folder (default `artifacts/battle/finisher-clips`).
pub const CLIPS_VARIABLE: &str = "DF_BATTLE_FINISHER_CLIPS";
/// The fal key, as the launcher names it; `FAL_KEY` is read when it is unset.
pub const FAL_KEY_VARIABLE: &str = "DF_FAL_KEY";
pub const FAL_KEY_FALLBACK_VARIABLE: &str = "FAL_KEY";

/// fal's HappyWan Reference-to-Video list price for one second of 480p clip, in micro-dollars:
/// $0.05/sec list ($0.025/sec during the 50%-off promo through 2027-01-14) on
/// fal.ai/models/alibaba/happy-wan/reference-to-video, read 2026-12-10 (a research input, not a
/// quote).
pub const DEFAULT_MICRO_DOLLARS_PER_SECOND: u64 = 50_000;
pub const DEFAULT_CLIP_SECONDS: u32 = 4;
pub const DEFAULT_MOST_PER_BATTLE: u32 = 1;
pub const DEFAULT_MOST_PER_HOUR: u32 = 2;
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(300);
pub const DEFAULT_FAKE_DELAY: Duration = Duration::from_secs(4);
pub const DEFAULT_LEDGER_PATH: &str = "artifacts/battle/finisher-ledger.json";
pub const DEFAULT_CLIPS_DIRECTORY: &str = "artifacts/battle/finisher-clips";
/// Accepted finisher clip lengths, in seconds (HappyWan 2..=45, Wan 3.0 2..=30, Wan 2.7 2..=10,
/// Seedance 2 4..=15; per-model bounds are enforced by `df_providers`).
const CLIP_SECONDS: std::ops::RangeInclusive<u32> = 2..=45;
/// One US dollar in micro-dollars.
const MICRO_DOLLARS_PER_DOLLAR: u64 = 1_000_000;

/// Output resolution tier for finishing-move clips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinisherResolution {
    P480,
    P720,
    P1080,
}

impl FinisherResolution {
    pub const ALL: [Self; 3] = [Self::P480, Self::P720, Self::P1080];

    pub fn key(self) -> &'static str {
        match self {
            Self::P480 => "480p",
            Self::P720 => "720p",
            Self::P1080 => "1080p",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tier| tier.key() == key)
    }

    /// The 16:9 frame dimensions requested for this resolution tier.
    pub fn frame_px(self) -> (u32, u32) {
        match self {
            Self::P480 => (854, 480),
            Self::P720 => (1280, 720),
            Self::P1080 => (1920, 1080),
        }
    }
}

/// Canonical list price estimate per generated second in micro-dollars for `model` at
/// `resolution`, delegated to `df_commerce::margin::video_tariff_micro_usd_per_second`.
pub fn default_micro_dollars_per_second(model: &str, resolution: FinisherResolution) -> u64 {
    df_commerce::margin::video_tariff_micro_usd_per_second(model, resolution.frame_px().1)
}

/// Finisher quality ladder tier: `good` (HappyWan), `best` (Seedance 2.5), or `backup` (Wan 3.0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinisherTier {
    /// Default dev/standard tier: HappyWan (`alibaba/happy-wan/reference-to-video`).
    Good,
    /// Flagship quality tier: Seedance 2.5 (`bytedance/seedance-2.5/reference-to-video`).
    Best,
    /// Fast reliable fallback tier (also directly selectable): Wan 3.0
    /// (`alibaba/wan-3.0/reference-to-video`).
    Backup,
}

impl FinisherTier {
    pub const ALL: [Self; 3] = [Self::Good, Self::Best, Self::Backup];

    pub fn key(self) -> &'static str {
        match self {
            Self::Good => "good",
            Self::Best => "best",
            Self::Backup => "backup",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tier| tier.key() == key)
    }

    /// Default fal model endpoint for this tier.
    pub fn default_model(self) -> &'static str {
        match self {
            Self::Good => df_providers::HAPPY_WAN_REFERENCE_TO_VIDEO,
            Self::Best => df_providers::SEEDANCE_25_REFERENCE_TO_VIDEO,
            Self::Backup => df_providers::WAN_3_REFERENCE_TO_VIDEO,
        }
    }
}

/// The three swappable model slots of the finisher ladder (`good`, `best`, `backup`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinisherLadder {
    pub good: String,
    pub best: String,
    pub backup: String,
}

impl Default for FinisherLadder {
    fn default() -> Self {
        Self {
            good: FinisherTier::Good.default_model().to_owned(),
            best: FinisherTier::Best.default_model().to_owned(),
            backup: FinisherTier::Backup.default_model().to_owned(),
        }
    }
}

impl FinisherLadder {
    /// Returns the configured model endpoint for `tier`.
    pub fn model_for(&self, tier: FinisherTier) -> &str {
        match tier {
            FinisherTier::Good => &self.good,
            FinisherTier::Best => &self.best,
            FinisherTier::Backup => &self.backup,
        }
    }
}

/// Which video makes the clips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinisherProvider {
    Off,
    /// A fixture clip from the battle assets, after a pretend delay; nothing is sent anywhere.
    Fake,
    /// Live video generation on fal (HappyWan, Seedance 2.5, Wan 3.0, Wan 2.7, or Seedance 2):
    /// a paid call.
    Fal,
}

impl FinisherProvider {
    pub const ALL: [Self; 3] = [Self::Off, Self::Fake, Self::Fal];

    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Fake => "fake",
            Self::Fal => "fal",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|provider| provider.key() == key)
    }
}

/// How the finisher runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinisherSettings {
    pub provider: FinisherProvider,
    pub tier: FinisherTier,
    pub ladder: FinisherLadder,
    /// Resolved primary endpoint (from `DF_BATTLE_FINISHER_MODEL` override, else `ladder[tier]`).
    pub model: String,
    pub resolution: FinisherResolution,
    pub clip_seconds: u32,
    pub most_per_battle: u32,
    pub most_per_hour: u32,
    /// The most the ledger may record as spent; `None` refuses the live provider.
    pub spend_cap_micro_dollars: Option<u64>,
    pub micro_dollars_per_second: u64,
    pub least_drama: Drama,
    pub deadline: Duration,
    pub fake_delay: Duration,
    pub ledger_path: PathBuf,
    pub clips_directory: PathBuf,
}

impl Default for FinisherSettings {
    fn default() -> Self {
        let ladder = FinisherLadder::default();
        let tier = FinisherTier::Good;
        let model = ladder.model_for(tier).to_owned();
        Self {
            provider: FinisherProvider::Off,
            tier,
            ladder,
            model,
            resolution: FinisherResolution::P480,
            clip_seconds: DEFAULT_CLIP_SECONDS,
            most_per_battle: DEFAULT_MOST_PER_BATTLE,
            most_per_hour: DEFAULT_MOST_PER_HOUR,
            spend_cap_micro_dollars: None,
            micro_dollars_per_second: DEFAULT_MICRO_DOLLARS_PER_SECOND,
            least_drama: Drama::Critical,
            deadline: DEFAULT_DEADLINE,
            fake_delay: DEFAULT_FAKE_DELAY,
            ledger_path: PathBuf::from(DEFAULT_LEDGER_PATH),
            clips_directory: PathBuf::from(DEFAULT_CLIPS_DIRECTORY),
        }
    }
}

impl FinisherSettings {
    /// The estimated cost of one clip, in micro-dollars.
    pub fn clip_cost_micro_dollars(&self) -> u64 {
        self.micro_dollars_per_second
            .saturating_mul(u64::from(self.clip_seconds))
    }

    /// The automatic backup fallback endpoint, or `None` when the primary model is already the
    /// configured backup model (avoiding a duplicate call to the same endpoint).
    pub fn backup_model(&self) -> Option<&str> {
        let backup = self.ladder.backup.as_str();
        (!backup.is_empty() && backup != self.model).then_some(backup)
    }

    /// Estimated cost in micro-dollars for a clip produced by `model` at this setting's
    /// resolution and length.
    pub fn clip_cost_for_model(&self, model: &str) -> u64 {
        if model == self.model {
            self.clip_cost_micro_dollars()
        } else {
            default_micro_dollars_per_second(model, self.resolution)
                .saturating_mul(u64::from(self.clip_seconds))
        }
    }
}

/// The settings and the fal key. The key is never printed.
pub struct FinisherSetup {
    pub settings: FinisherSettings,
    fal_key: Option<String>,
}

impl fmt::Debug for FinisherSetup {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FinisherSetup")
            .field("settings", &self.settings)
            .field("has_fal_key", &self.fal_key.is_some())
            .finish()
    }
}

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

impl FinisherSetup {
    /// The settings `lookup` gives (a variable's value, `None` when unset or empty).
    pub fn read(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let defaults = FinisherSettings::default();
        let read = |name: &str, parse: &dyn Fn(&str) -> bool| {
            let value = lookup(name)?;
            if parse(&value) {
                Some(value)
            } else {
                record(format!("BATTLE finisher setting_invalid name={name}"));
                None
            }
        };
        let number = |name: &str, valid: &dyn Fn(u64) -> bool| -> Option<u64> {
            read(name, &|text| text.parse::<u64>().is_ok_and(valid))?
                .parse()
                .ok()
        };
        let small = |name: &str, valid: &dyn Fn(u64) -> bool| -> Option<u32> {
            number(name, &|value| u32::try_from(value).is_ok() && valid(value))
                .and_then(|value| u32::try_from(value).ok())
        };
        let ladder = FinisherLadder {
            good: lookup(GOOD_MODEL_VARIABLE).unwrap_or(defaults.ladder.good),
            best: lookup(BEST_MODEL_VARIABLE).unwrap_or(defaults.ladder.best),
            backup: lookup(BACKUP_MODEL_VARIABLE).unwrap_or(defaults.ladder.backup),
        };
        let tier = read(TIER_VARIABLE, &|text| {
            FinisherTier::from_key(text).is_some()
        })
        .and_then(|text| FinisherTier::from_key(&text))
        .unwrap_or(defaults.tier);
        let model = lookup(MODEL_VARIABLE).unwrap_or_else(|| ladder.model_for(tier).to_owned());
        let resolution = read(RESOLUTION_VARIABLE, &|text| {
            FinisherResolution::from_key(text).is_some()
        })
        .and_then(|text| FinisherResolution::from_key(&text))
        .unwrap_or(defaults.resolution);
        let default_rate = default_micro_dollars_per_second(&model, resolution);
        let settings = FinisherSettings {
            provider: read(FINISHER_VARIABLE, &|text| {
                FinisherProvider::from_key(text).is_some()
            })
            .and_then(|text| FinisherProvider::from_key(&text))
            .unwrap_or(defaults.provider),
            tier,
            ladder,
            model,
            resolution,
            clip_seconds: small(SECONDS_VARIABLE, &|value| {
                u32::try_from(value).is_ok_and(|seconds| CLIP_SECONDS.contains(&seconds))
            })
            .unwrap_or(defaults.clip_seconds),
            most_per_battle: small(PER_BATTLE_VARIABLE, &|_| true)
                .unwrap_or(defaults.most_per_battle),
            most_per_hour: small(PER_HOUR_VARIABLE, &|_| true).unwrap_or(defaults.most_per_hour),
            spend_cap_micro_dollars: read(SPEND_CAP_VARIABLE, &|text| {
                parse_micro_dollars(text).is_some()
            })
            .and_then(|text| parse_micro_dollars(&text)),
            micro_dollars_per_second: read(USD_PER_SECOND_VARIABLE, &|text| {
                parse_micro_dollars(text).is_some()
            })
            .and_then(|text| parse_micro_dollars(&text))
            .unwrap_or(default_rate),
            least_drama: read(LEAST_DRAMA_VARIABLE, &|text| {
                Drama::from_key(text).is_some()
            })
            .and_then(|text| Drama::from_key(&text))
            .unwrap_or(defaults.least_drama),
            deadline: number(DEADLINE_S_VARIABLE, &|seconds| seconds > 0)
                .map_or(defaults.deadline, Duration::from_secs),
            fake_delay: number(FAKE_DELAY_MS_VARIABLE, &|_| true)
                .map_or(defaults.fake_delay, Duration::from_millis),
            ledger_path: lookup(LEDGER_VARIABLE).map_or(defaults.ledger_path, PathBuf::from),
            clips_directory: lookup(CLIPS_VARIABLE).map_or(defaults.clips_directory, PathBuf::from),
        };
        let fal_key = (settings.provider == FinisherProvider::Fal)
            .then(|| lookup(FAL_KEY_VARIABLE).or_else(|| lookup(FAL_KEY_FALLBACK_VARIABLE)))
            .flatten();
        Self { settings, fal_key }
    }

    /// The fal key, read only when the settings name `fal`.
    pub fn fal_key(&self) -> Option<&str> {
        self.fal_key.as_deref()
    }
}

/// `text` (`2`, `2.5`, `0.2419`; at most six decimals) in micro-dollars.
pub fn parse_micro_dollars(text: &str) -> Option<u64> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty()
        || fraction.len() > 6
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let whole: u64 = whole.parse().ok()?;
    let fraction: u64 = format!("{fraction:0<6}").parse().ok()?;
    whole
        .checked_mul(MICRO_DOLLARS_PER_DOLLAR)?
        .checked_add(fraction)
}
