//! The finisher's settings, read from the variables the binary passes in
//! (planning/battle-finisher.md lists each). Off by default. The live provider needs
//! `DF_BATTLE_FINISHER=fal`, a spend cap and a fal key; without any of them the finisher stays
//! off. A malformed value keeps its default and is named in a `BATTLE finisher setting_invalid`
//! line.
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use df_battlefield::finisher::Drama;

/// `off`, `fake` or `fal`: which video the finisher asks for clips (default `off`).
pub const FINISHER_VARIABLE: &str = "DF_BATTLE_FINISHER";
/// The fal endpoint (default [`df_providers::SEEDANCE_2_FAST_REFERENCE_TO_VIDEO`]).
pub const MODEL_VARIABLE: &str = "DF_BATTLE_FINISHER_MODEL";
/// The clip's length in whole seconds, 4 to 15 (default 5).
pub const SECONDS_VARIABLE: &str = "DF_BATTLE_FINISHER_SECONDS";
/// Most clips asked for in one battle (default 1).
pub const PER_BATTLE_VARIABLE: &str = "DF_BATTLE_FINISHER_PER_BATTLE";
/// Most clips asked for in any hour (default 2).
pub const PER_HOUR_VARIABLE: &str = "DF_BATTLE_FINISHER_PER_HOUR";
/// The most the ledger may ever record as spent, in US dollars (`2.00`); required for `fal`.
pub const SPEND_CAP_VARIABLE: &str = "DF_BATTLE_FINISHER_SPEND_CAP_USD";
/// The estimated price of one second of clip, in US dollars (default `0.2419`).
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

/// fal's fast Seedance 2 price for one second of 720p clip, in micro-dollars: $0.2419 on
/// fal.ai/models/bytedance/seedance-2.0/fast/reference-to-video, read 2026-12-08 (a research
/// input, not a quote).
pub const DEFAULT_MICRO_DOLLARS_PER_SECOND: u64 = 241_900;
pub const DEFAULT_CLIP_SECONDS: u32 = 5;
pub const DEFAULT_MOST_PER_BATTLE: u32 = 1;
pub const DEFAULT_MOST_PER_HOUR: u32 = 2;
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(300);
pub const DEFAULT_FAKE_DELAY: Duration = Duration::from_secs(4);
pub const DEFAULT_LEDGER_PATH: &str = "artifacts/battle/finisher-ledger.json";
pub const DEFAULT_CLIPS_DIRECTORY: &str = "artifacts/battle/finisher-clips";
/// Seedance 2's clip lengths, in seconds.
const CLIP_SECONDS: std::ops::RangeInclusive<u32> = 4..=15;
/// One US dollar in micro-dollars.
const MICRO_DOLLARS_PER_DOLLAR: u64 = 1_000_000;

/// Which video makes the clips.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FinisherProvider {
    Off,
    /// A fixture clip from the battle assets, after a pretend delay; nothing is sent anywhere.
    Fake,
    /// Seedance 2 on fal: a paid call.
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
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FinisherSettings {
    pub provider: FinisherProvider,
    pub model: String,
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
        Self {
            provider: FinisherProvider::Off,
            model: df_providers::SEEDANCE_2_FAST_REFERENCE_TO_VIDEO.to_owned(),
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
        let settings = FinisherSettings {
            provider: read(FINISHER_VARIABLE, &|text| {
                FinisherProvider::from_key(text).is_some()
            })
            .and_then(|text| FinisherProvider::from_key(&text))
            .unwrap_or(defaults.provider),
            model: lookup(MODEL_VARIABLE).unwrap_or(defaults.model),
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
            .unwrap_or(defaults.micro_dollars_per_second),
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
