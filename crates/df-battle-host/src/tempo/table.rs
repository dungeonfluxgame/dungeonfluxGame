//! The battle music table (`assets/battle/audio/music.json`): the tempo engine's policy, what each
//! battle impulse does to it, how the battle's state sets the tension it settles toward, the
//! tracks by id, the cue profiles (a closed `when` on the tempo, a pool of tracks and per-scene
//! pools) and the stingers. The policy, impulse and `when` fields are the market-thread music
//! tables' (`development/market-threads/*.music.json`); the tracks name existing files instead of
//! a composer's prompt, and a profile's optional `compose` asks for one more variant.
//!
//! A table that does not read or does not hold together is a typed refusal; the battle then plays
//! without music.
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use df_battlefield::wire::MusicPhase;
use df_tempo::cue::{CueCondition, CueRules, Momentum, RecentCondition};
use df_tempo::presentation::{PresentationPolicy, TempoPhase};

use super::limits::{
    MAXIMUM_COMPOSE_LENGTH_MS, MAXIMUM_CROSSFADE_MS, MAXIMUM_PERMILLE, MAXIMUM_PROMPT_CHARACTERS,
    MAXIMUM_TABLE_BYTES, MAXIMUM_TABLE_ENTRIES, MAXIMUM_VOLUME_PERCENT, MAXIMUM_WINDOW_MS,
    MINIMUM_COMPOSE_LENGTH_MS,
};

/// A battle event as the music hears it: the closed set of impulse kinds a table may tune.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BattleImpulse {
    BattleStart,
    RoundStart,
    HitOnHero,
    HitOnFoe,
    HeroBloodied,
    HeroDown,
    HeroDead,
    FoeDown,
    BossTurn,
    BossDown,
    Critical,
    Fumble,
    BigSpell,
    Heal,
    Victory,
    Defeat,
}

impl BattleImpulse {
    pub const ALL: [Self; 16] = [
        Self::BattleStart,
        Self::RoundStart,
        Self::HitOnHero,
        Self::HitOnFoe,
        Self::HeroBloodied,
        Self::HeroDown,
        Self::HeroDead,
        Self::FoeDown,
        Self::BossTurn,
        Self::BossDown,
        Self::Critical,
        Self::Fumble,
        Self::BigSpell,
        Self::Heal,
        Self::Victory,
        Self::Defeat,
    ];

    /// Its serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::BattleStart => "battle_start",
            Self::RoundStart => "round_start",
            Self::HitOnHero => "hit_on_hero",
            Self::HitOnFoe => "hit_on_foe",
            Self::HeroBloodied => "hero_bloodied",
            Self::HeroDown => "hero_down",
            Self::HeroDead => "hero_dead",
            Self::FoeDown => "foe_down",
            Self::BossTurn => "boss_turn",
            Self::BossDown => "boss_down",
            Self::Critical => "critical",
            Self::Fumble => "fumble",
            Self::BigSpell => "big_spell",
            Self::Heal => "heal",
            Self::Victory => "victory",
            Self::Defeat => "defeat",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|impulse| impulse.key() == key)
    }
}

/// A momentum a profile may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MomentumKey {
    Rising,
    Falling,
    Stable,
}

impl MomentumKey {
    pub const ALL: [Self; 3] = [Self::Rising, Self::Falling, Self::Stable];

    /// Its serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Rising => "rising",
            Self::Falling => "falling",
            Self::Stable => "stable",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|momentum| momentum.key() == key)
    }

    fn momentum(self) -> Momentum {
        match self {
            Self::Rising => Momentum::Rising,
            Self::Falling => Momentum::Falling,
            Self::Stable => Momentum::Stable,
        }
    }
}

/// The battle music table file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicTable {
    pub version: u32,
    pub policy: PolicyData,
    pub director: DirectorData,
    pub tension: TensionData,
    pub impulses: Vec<ImpulseRule>,
    /// The folder of the tracks' files, relative to the table's folder.
    pub music_directory: String,
    pub tracks: Vec<TrackData>,
    /// The profile that plays when no `when` holds.
    pub base: String,
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub stingers: Vec<StingerData>,
}

/// The engine's policy (the market-thread tables' `policy`): milliseconds and permille.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyData {
    pub inertia_half_life_ms: u32,
    pub decay_half_life_ms: u32,
    pub fatigue_half_life_ms: u32,
    pub fatigue_charge_permille: u16,
    pub fatigue_attenuation_permille: u16,
    /// Where calm gives way to build, build to anticipation, anticipation to peak.
    pub thresholds: [u16; 3],
    pub hysteresis_permille: u16,
    /// The intensity before the fight and after it settles.
    pub rest_permille: u16,
    /// Inertia within this far of zero is a stable momentum.
    pub momentum_deadband_permille: u16,
}

impl PolicyData {
    pub fn presentation(self) -> PresentationPolicy {
        PresentationPolicy {
            inertia_half_life_millis: self.inertia_half_life_ms,
            decay_half_life_millis: self.decay_half_life_ms,
            fatigue_half_life_millis: self.fatigue_half_life_ms,
            fatigue_charge_permille: self.fatigue_charge_permille,
            fatigue_attenuation_permille: self.fatigue_attenuation_permille,
            thresholds: self.thresholds,
            hysteresis_permille: self.hysteresis_permille,
        }
    }
}

/// How the director changes cues and spaces stingers.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectorData {
    /// How long a cue plays before another may replace it.
    pub min_dwell_ms: u64,
    pub hold_margin_permille: u16,
    /// The shortest time between two stingers of the same kind. Victory and defeat always play.
    pub stinger_gap_ms: u64,
    /// How long a change must stay wanted before it happens (an interrupting cue does not wait).
    pub confirm_ms: u64,
}

/// How the battle's state sets the tension the tempo settles toward, in permille added to the
/// policy's rest while the fight runs (capped at `maximum_permille`).
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TensionData {
    /// Added once the fight runs.
    pub combat_permille: u16,
    /// Times the share of the heroes' hit points lost.
    pub hero_loss_permille: u16,
    /// Times how even the two sides' remaining hit point shares are (1 is a dead heat).
    pub closeness_permille: u16,
    /// Times the share of heroes at 0 hit points or dead.
    pub heroes_down_permille: u16,
    pub maximum_permille: u16,
    /// A foe whose maximum hit points are at least this permille of the heroes' mean is a boss:
    /// its turns and its fall are their own impulses.
    pub boss_hit_points_permille: u16,
}

/// What one battle impulse does to the tempo.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImpulseRule {
    pub kind: BattleImpulse,
    /// The push at full strength, in permille (-1000 to 1000).
    pub impulse_permille: i16,
    /// A release: the engine classifies the phase as a release and the push cannot lift it.
    #[serde(default)]
    pub release: bool,
}

/// One music file by id.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackData {
    pub id: String,
    /// The file's name in the table's music directory.
    pub file: String,
    /// The loop's length when it is a beat-aligned layer: a cue changing between layers of the
    /// same loop length keeps its place in the bar. 0: unaligned, start at the top.
    #[serde(default)]
    pub loop_ms: u32,
}

/// When a profile applies (the market-thread tables' `when`): every field present must hold.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Condition {
    pub phases: Option<Vec<MusicPhase>>,
    pub intensity_min: Option<u16>,
    pub intensity_max: Option<u16>,
    pub momentum: Option<MomentumKey>,
    pub recent: Option<RecentData>,
}

/// An impulse of one of `kinds` within the last `within_ms`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecentData {
    pub kinds: Vec<BattleImpulse>,
    pub within_ms: u64,
}

/// One cue the director can play.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub id: String,
    #[serde(default)]
    pub when: Condition,
    /// Its tracks by id; each start of the cue takes the next.
    pub tracks: Vec<String>,
    /// A scene's own pool (by scene id), in place of `tracks` there.
    #[serde(default)]
    pub scenes: BTreeMap<String, Vec<String>>,
    pub volume_percent: u8,
    pub crossfade_ms: u32,
    #[serde(rename = "loop", default = "loops")]
    pub looping: bool,
    /// Whether it replaces the playing cue at once, before that one's minimum dwell (an outcome).
    #[serde(default)]
    pub interrupts: bool,
    /// What a new variant of this cue is composed from, when the budget allows one.
    #[serde(default)]
    pub compose: Option<ComposeData>,
}

fn loops() -> bool {
    true
}

/// A composer's prompt and the length asked for.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComposeData {
    pub prompt: String,
    pub length_ms: u32,
}

/// The stinger an impulse fires.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StingerData {
    pub kind: BattleImpulse,
    /// Its tracks by id; each firing takes the next.
    pub tracks: Vec<String>,
    pub volume_percent: u8,
    /// How long the music ducks under it.
    pub duck_ms: u32,
}

/// Why a music table was refused.
#[derive(Debug)]
pub enum MusicTableError {
    /// The file could not be read.
    Unreadable(std::io::Error),
    TooLarge,
    Json(serde_json::Error),
    Invalid {
        cause: TableCause,
    },
}

impl std::fmt::Display for MusicTableError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable(error) => write!(formatter, "the music table cannot be read: {error}"),
            Self::TooLarge => formatter.write_str("the music table is too large"),
            Self::Json(error) => write!(formatter, "the music table is not valid: {error}"),
            Self::Invalid { cause } => write!(formatter, "the music table is refused: {cause:?}"),
        }
    }
}

impl std::error::Error for MusicTableError {}

/// What in a table does not hold together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableCause {
    NoProfiles,
    TooMany,
    InvalidPolicy,
    InvalidDirector,
    InvalidTension,
    InvalidMusicDirectory,
    InvalidImpulse { kind: BattleImpulse },
    DuplicateImpulse { kind: BattleImpulse },
    InvalidTrack { id: String },
    DuplicateId { id: String },
    UnknownTrack { id: String },
    UnknownBase,
    InvalidProfile { id: String },
    InvalidStinger { kind: BattleImpulse },
}

impl MusicTable {
    /// Reads and checks the table at `path`.
    pub fn read(path: &Path) -> Result<Self, MusicTableError> {
        let length = std::fs::metadata(path)
            .map_err(MusicTableError::Unreadable)?
            .len();
        if length > MAXIMUM_TABLE_BYTES {
            return Err(MusicTableError::TooLarge);
        }
        let bytes = std::fs::read(path).map_err(MusicTableError::Unreadable)?;
        Self::from_json(&bytes)
    }

    /// Reads and checks a table from its JSON.
    pub fn from_json(bytes: &[u8]) -> Result<Self, MusicTableError> {
        let table: Self = serde_json::from_slice(bytes).map_err(MusicTableError::Json)?;
        table
            .check()
            .map_err(|cause| MusicTableError::Invalid { cause })?;
        Ok(table)
    }

    fn check(&self) -> Result<(), TableCause> {
        if self.profiles.is_empty() {
            return Err(TableCause::NoProfiles);
        }
        if [
            self.profiles.len(),
            self.tracks.len(),
            self.impulses.len(),
            self.stingers.len(),
        ]
        .iter()
        .any(|count| *count > MAXIMUM_TABLE_ENTRIES)
        {
            return Err(TableCause::TooMany);
        }
        self.policy
            .presentation()
            .validate()
            .map_err(|_| TableCause::InvalidPolicy)?;
        if self.policy.rest_permille > MAXIMUM_PERMILLE
            || self.policy.momentum_deadband_permille > MAXIMUM_PERMILLE
        {
            return Err(TableCause::InvalidPolicy);
        }
        let director = self.director;
        if director.min_dwell_ms > MAXIMUM_WINDOW_MS
            || director.stinger_gap_ms > MAXIMUM_WINDOW_MS
            || director.confirm_ms > MAXIMUM_WINDOW_MS
            || director.hold_margin_permille > MAXIMUM_PERMILLE
        {
            return Err(TableCause::InvalidDirector);
        }
        let tension = self.tension;
        if [
            tension.combat_permille,
            tension.hero_loss_permille,
            tension.closeness_permille,
            tension.heroes_down_permille,
            tension.maximum_permille,
        ]
        .iter()
        .any(|permille| *permille > MAXIMUM_PERMILLE)
        {
            return Err(TableCause::InvalidTension);
        }
        if !is_safe_music_directory(&self.music_directory) {
            return Err(TableCause::InvalidMusicDirectory);
        }
        let mut kinds = HashSet::new();
        for rule in &self.impulses {
            if !kinds.insert(rule.kind) {
                return Err(TableCause::DuplicateImpulse { kind: rule.kind });
            }
            if !(-1_000..=1_000).contains(&rule.impulse_permille) {
                return Err(TableCause::InvalidImpulse { kind: rule.kind });
            }
        }
        let mut ids = HashSet::new();
        for track in &self.tracks {
            if !plain_name(&track.id) || !plain_name(&track.file) {
                return Err(TableCause::InvalidTrack {
                    id: track.id.clone(),
                });
            }
            if !ids.insert(track.id.as_str()) {
                return Err(TableCause::DuplicateId {
                    id: track.id.clone(),
                });
            }
        }
        let known = |id: &String| {
            if ids.contains(id.as_str()) {
                Ok(())
            } else {
                Err(TableCause::UnknownTrack { id: id.clone() })
            }
        };
        let mut profiles = HashSet::new();
        for profile in &self.profiles {
            if !plain_name(&profile.id) || !profiles.insert(profile.id.as_str()) {
                return Err(TableCause::DuplicateId {
                    id: profile.id.clone(),
                });
            }
            profile.tracks.iter().try_for_each(known)?;
            profile.scenes.values().flatten().try_for_each(known)?;
            if !profile.check() {
                return Err(TableCause::InvalidProfile {
                    id: profile.id.clone(),
                });
            }
        }
        if !profiles.contains(self.base.as_str()) {
            return Err(TableCause::UnknownBase);
        }
        for stinger in &self.stingers {
            stinger.tracks.iter().try_for_each(known)?;
            if stinger.tracks.is_empty()
                || stinger.volume_percent > MAXIMUM_VOLUME_PERCENT
                || stinger.duck_ms > MAXIMUM_CROSSFADE_MS
            {
                return Err(TableCause::InvalidStinger { kind: stinger.kind });
            }
        }
        Ok(())
    }

    /// The impulse rule of `kind`, when the table tunes it.
    pub fn impulse(&self, kind: BattleImpulse) -> Option<&ImpulseRule> {
        self.impulses.iter().find(|rule| rule.kind == kind)
    }

    /// The stinger `kind` fires, when the table has one.
    pub fn stinger(&self, kind: BattleImpulse) -> Option<&StingerData> {
        self.stingers.iter().find(|stinger| stinger.kind == kind)
    }

    pub fn track(&self, id: &str) -> Option<&TrackData> {
        self.tracks.iter().find(|track| track.id == id)
    }

    /// The place of the base profile. A checked table has one.
    pub fn base_index(&self) -> usize {
        self.profiles
            .iter()
            .position(|profile| profile.id == self.base)
            .unwrap_or_default()
    }

    /// The director's rules.
    pub fn cue_rules(&self) -> CueRules {
        CueRules {
            min_dwell_ms: self.director.min_dwell_ms,
            hold_margin_permille: self.director.hold_margin_permille,
        }
    }

    /// Every profile's `when` in the engine's terms, in table order.
    pub fn conditions(&self) -> Vec<CueCondition> {
        self.profiles
            .iter()
            .map(|profile| {
                let when = &profile.when;
                CueCondition {
                    phases: when
                        .phases
                        .as_ref()
                        .map(|phases| phases.iter().copied().map(tempo_phase).collect()),
                    intensity_min: when.intensity_min,
                    intensity_max: when.intensity_max,
                    momentum: when.momentum.map(MomentumKey::momentum),
                    recent: when.recent.as_ref().map(|recent| RecentCondition {
                        kinds: recent
                            .kinds
                            .iter()
                            .map(|kind| kind.key().to_owned())
                            .collect(),
                        within_ms: recent.within_ms,
                    }),
                }
            })
            .collect()
    }

    /// The file of track `id`, the table being in `table_directory`.
    pub fn track_file(&self, table_directory: &Path, id: &str) -> Option<PathBuf> {
        self.track(id).map(|track| {
            table_directory
                .join(&self.music_directory)
                .join(&track.file)
        })
    }
}

impl Profile {
    /// The tracks of this cue in `scene`.
    pub fn pool(&self, scene: &str) -> &[String] {
        self.scenes.get(scene).unwrap_or(&self.tracks)
    }

    fn check(&self) -> bool {
        let when = &self.when;
        let bounds_hold = when
            .intensity_min
            .zip(when.intensity_max)
            .is_none_or(|(low, high)| low <= high)
            && when.intensity_min.is_none_or(|low| low <= MAXIMUM_PERMILLE)
            && when
                .intensity_max
                .is_none_or(|high| high <= MAXIMUM_PERMILLE);
        let recent_holds = when.recent.as_ref().is_none_or(|recent| {
            !recent.kinds.is_empty()
                && recent.within_ms > 0
                && recent.within_ms <= MAXIMUM_WINDOW_MS
        });
        let compose_holds = self.compose.as_ref().is_none_or(|compose| {
            !compose.prompt.trim().is_empty()
                && compose.prompt.chars().count() <= MAXIMUM_PROMPT_CHARACTERS
                && (MINIMUM_COMPOSE_LENGTH_MS..=MAXIMUM_COMPOSE_LENGTH_MS)
                    .contains(&compose.length_ms)
        });
        !self.tracks.is_empty()
            && when.phases.as_ref().is_none_or(|phases| !phases.is_empty())
            && bounds_hold
            && recent_holds
            && compose_holds
            && self.volume_percent <= MAXIMUM_VOLUME_PERCENT
            && self.crossfade_ms <= MAXIMUM_CROSSFADE_MS
    }
}

/// The engine's phase of a wire phase.
pub fn tempo_phase(phase: MusicPhase) -> TempoPhase {
    match phase {
        MusicPhase::Calm => TempoPhase::Calm,
        MusicPhase::Build => TempoPhase::Build,
        MusicPhase::Anticipation => TempoPhase::Anticipation,
        MusicPhase::Peak => TempoPhase::Peak,
        MusicPhase::Release => TempoPhase::Release,
    }
}

/// The wire's phase of an engine phase.
pub fn music_phase(phase: TempoPhase) -> MusicPhase {
    match phase {
        TempoPhase::Calm => MusicPhase::Calm,
        TempoPhase::Build => MusicPhase::Build,
        TempoPhase::Anticipation => MusicPhase::Anticipation,
        TempoPhase::Peak => MusicPhase::Peak,
        TempoPhase::Release => MusicPhase::Release,
    }
}

/// The shipped shared music directory relative to `assets/battle/audio/music.json`.
pub(crate) const SHIPPED_MUSIC_DIRECTORY: &str = "../../music";

/// Checks that `music_directory` is either the shipped sibling music directory (`../../music`) or
/// a relative path consisting exclusively of `Component::Normal` segments (rejecting `..`, `.`,
/// root/prefix paths, backslashes, drive colons, and control characters).
fn is_safe_music_directory(dir: &str) -> bool {
    if dir == SHIPPED_MUSIC_DIRECTORY {
        return true;
    }
    if dir.is_empty()
        || dir.starts_with('/')
        || dir.contains('\\')
        || dir.contains(':')
        || dir.chars().any(char::is_control)
    {
        return false;
    }
    let mut has_normal = false;
    for component in Path::new(dir).components() {
        match component {
            std::path::Component::Normal(part) if !part.is_empty() => {
                has_normal = true;
            }
            _ => return false,
        }
    }
    has_normal
}

/// A track id, profile id or file name: letters, digits, '-', '_' and '.', not starting with '.'.
pub fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}
