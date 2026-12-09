//! The battle's sound library: which sound an event gets, read from the manifest
//! (`assets/battle/audio/manifest.json`, served at [`crate::wire::path::AUDIO_FILE`]). A sound is
//! an id with one or more variant files, a category (its mixer bus) and a gain; the manifest maps
//! weapons, missiles, effect families, conditions, creature kinds, feed events, floor surfaces and
//! scene ambience sets to sound ids. Files are named `<source>/<path>`, where the manifest's
//! `sources` say which folder each source is, so the shared UI effects are reused in place. This
//! module only picks sounds; when they play is `audio_cues`' and the playing the page's.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::wire::Side;

/// The loudest a sound's manifest gain may be, in decibels.
pub const LOUDEST_GAIN_DB: f32 = 12.0;
/// The widest a sound's playback-rate jitter may be, as a share of normal speed.
pub const WIDEST_PITCH_JITTER: f32 = 0.25;

/// What a sound is for, which also picks its mixer bus. Closed: the page has a bus for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Sfx,
    Voice,
    /// A long seamless loop under a scene.
    AmbienceBed,
    /// A sparse sound of a scene's life, placed at random in time and stereo.
    AmbienceOneShot,
    Music,
    Ui,
}

impl Category {
    pub const ALL: [Self; 6] = [
        Self::Sfx,
        Self::Voice,
        Self::AmbienceBed,
        Self::AmbienceOneShot,
        Self::Music,
        Self::Ui,
    ];

    /// Its serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Sfx => "sfx",
            Self::Voice => "voice",
            Self::AmbienceBed => "ambience_bed",
            Self::AmbienceOneShot => "ambience_one_shot",
            Self::Music => "music",
            Self::Ui => "ui",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|category| category.key() == key)
    }

    pub fn bus(self) -> Bus {
        match self {
            Self::Sfx => Bus::Sfx,
            Self::Voice => Bus::Voice,
            Self::AmbienceBed | Self::AmbienceOneShot => Bus::Ambience,
            Self::Music => Bus::Music,
            Self::Ui => Bus::Ui,
        }
    }
}

/// A mixer bus: each has its own volume, all feed the master.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bus {
    Music,
    Ambience,
    Sfx,
    Voice,
    Ui,
}

impl Bus {
    pub const ALL: [Self; 5] = [
        Self::Music,
        Self::Ambience,
        Self::Sfx,
        Self::Voice,
        Self::Ui,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Music => "music",
            Self::Ambience => "ambience",
            Self::Sfx => "sfx",
            Self::Voice => "voice",
            Self::Ui => "ui",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|bus| bus.key() == key)
    }

    /// Its name in the settings panel.
    pub fn label(self) -> &'static str {
        match self {
            Self::Music => "Music",
            Self::Ambience => "Ambience",
            Self::Sfx => "Effects",
            Self::Voice => "Voices",
            Self::Ui => "Cues",
        }
    }
}

/// One sound: its variant files, played one at a time without an immediate repeat.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sound {
    pub category: Category,
    /// `<source>/<path>` of each variant.
    pub files: Vec<String>,
    #[serde(default)]
    pub gain_db: f32,
    /// How far each play's speed (and pitch) wanders from normal, as a share; 0 keeps it.
    #[serde(default)]
    pub pitch_jitter: f32,
    /// Whether the ambience and music duck under it (a big moment).
    #[serde(default)]
    pub ducks: bool,
}

/// A melee class's sounds (`melee_classes.<class>`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeleeSounds {
    pub swing: String,
    pub hit: String,
    pub miss: String,
}

/// A missile class's sounds (`ranged_classes.<class>`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RangedSounds {
    pub launch: String,
    pub hit: String,
    pub miss: String,
}

/// An effect family's sounds (`families.<family>`, by the effect library's family id).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FamilySounds {
    /// Casting, or launching a bolt or a beam.
    pub cast: String,
    /// Striking a creature.
    pub impact: String,
    /// An area going off.
    pub area: String,
    /// A form on a creature without a roll (a heal, a blessing, a save spell).
    pub on: String,
    /// Whether a non-spell blow or shot of this family is a weapon's: it sounds the weapon's own
    /// swing, hit and miss (`melee`, `ranged`) instead of these.
    #[serde(default)]
    pub weapon: bool,
}

/// A creature's three cries (`voices.sets.<set>`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceSet {
    pub effort: String,
    pub pain: String,
    pub down: String,
}

/// Which cries a combatant has: by its id, else its kind, else its side.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Voices {
    pub sets: BTreeMap<String, VoiceSet>,
    /// The set of a creature kind (`goblin`), by the rules' kind id.
    pub kinds: BTreeMap<String, String>,
    /// The set of one combatant (`hero-8`), by its id.
    pub combatants: BTreeMap<String, String>,
    pub heroes: String,
    pub enemies: String,
}

/// The sounds of feed events with no effect of their own.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventSounds {
    pub turn_start: String,
    pub round_start: String,
    pub death_save: String,
    /// A creature dropping to the ground.
    pub fall: String,
    /// Over a critical hit's impact.
    pub critical: String,
}

/// The sounds of a dice moment's beats (`dice_moment::DiceCue`): the throw, the held breath,
/// the number slamming in, and a natural 20 or 1.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiceSounds {
    pub throw: String,
    pub breath: String,
    pub reveal: String,
    pub critical: String,
    pub fumble: String,
}

/// A loop under a scene.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bed {
    pub sound: String,
    #[serde(default)]
    pub gain_db: f32,
}

/// A sound of a scene's life, played now and then at a random gain and stereo place.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OneShotPool {
    pub sound: String,
    /// The shortest and longest wait before it plays again, in seconds.
    pub every_s: [f32; 2],
    /// The quietest and loudest it plays, in decibels.
    pub gain_db: [f32; 2],
}

/// A scene's lived-in sound (`ambience.<set>`, named by a scene's `audio.ambience`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AmbienceSet {
    pub beds: Vec<Bed>,
    pub one_shots: Vec<OneShotPool>,
    /// The floor surfaces the scene's footsteps pick from (`footsteps` keys).
    pub footsteps: Vec<String>,
}

/// The sound library (`assets/battle/audio/manifest.json`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioManifest {
    pub version: u32,
    /// Each source's folder, relative to the sound library's folder.
    pub sources: BTreeMap<String, String>,
    pub sounds: BTreeMap<String, Sound>,
    /// The melee class of a weapon or stat-block action, by the rules' attack id.
    pub melee: BTreeMap<String, String>,
    /// The melee class of an attack the manifest does not name, by its damage type.
    pub melee_damage: BTreeMap<String, String>,
    pub melee_classes: BTreeMap<String, MeleeSounds>,
    /// The class of a melee attack named by neither.
    pub melee_default: String,
    /// The missile class of a ranged attack, by the rules' attack id.
    pub ranged: BTreeMap<String, String>,
    pub ranged_classes: BTreeMap<String, RangedSounds>,
    pub ranged_default: String,
    /// Each effect family's sounds, by the effect library's family id.
    pub families: BTreeMap<String, FamilySounds>,
    /// The sound family of an effect family the manifest does not name, by its damage type.
    pub damage_families: BTreeMap<String, String>,
    /// The sound family of an effect named by neither: a plain hit and whoosh.
    pub family_default: String,
    pub teleport: String,
    pub summon: String,
    /// The sound of a condition taking hold, by the rules' condition id.
    pub conditions: BTreeMap<String, String>,
    pub voices: Voices,
    /// A creature kind's call on its turn (`goblin`: a cackle).
    pub calls: BTreeMap<String, String>,
    pub events: EventSounds,
    pub dice: DiceSounds,
    /// A footstep's sound, by floor surface.
    pub footsteps: BTreeMap<String, String>,
    pub ambience: BTreeMap<String, AmbienceSet>,
}

/// Why a manifest cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioManifestError {
    /// `at` names a sound, class, set, surface or source the manifest lacks.
    Unknown { at: String, missing: String },
    /// A sound has no files, or a file is not `<source>/<path>` inside its source.
    InvalidFile { sound: String, file: String },
    /// A sound's gain or pitch jitter, or a pool's range, is out of bounds.
    InvalidRange { at: String },
}

impl std::fmt::Display for AudioManifestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unknown { at, missing } => {
                write!(formatter, "{at} names {missing}, which the manifest lacks")
            }
            Self::InvalidFile { sound, file } => {
                write!(formatter, "sound {sound} has an invalid file {file:?}")
            }
            Self::InvalidRange { at } => write!(formatter, "{at} is out of range"),
        }
    }
}

impl std::error::Error for AudioManifestError {}

/// The source and the path inside it of a manifest file `<source>/<path>`; `None` for a path
/// that could leave its source (empty, absolute, `..` or a backslash).
pub fn split_file(file: &str) -> Option<(&str, &str)> {
    let (source, path) = file.split_once('/')?;
    let inside = !source.is_empty()
        && !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && path.split('/').all(|part| !part.is_empty() && part != "..");
    inside.then_some((source, path))
}

impl AudioManifest {
    /// Checks every id the manifest names exists and every sound has valid files and ranges, so a
    /// lookup never lacks a sound.
    pub fn validate(&self) -> Result<(), AudioManifestError> {
        for (id, sound) in &self.sounds {
            self.validate_sound(id, sound)?;
        }
        let unknown = |at: String, missing: &str| AudioManifestError::Unknown {
            at,
            missing: missing.to_owned(),
        };
        let melee = self
            .melee
            .iter()
            .chain(&self.melee_damage)
            .map(|(key, class)| (format!("melee {key}"), class))
            .chain([("melee_default".to_owned(), &self.melee_default)]);
        for (at, class) in melee {
            if !self.melee_classes.contains_key(class) {
                return Err(unknown(at, class));
            }
        }
        let families = self
            .damage_families
            .iter()
            .map(|(key, family)| (format!("damage family {key}"), family))
            .chain([("family_default".to_owned(), &self.family_default)]);
        for (at, family) in families {
            if !self.families.contains_key(family) {
                return Err(unknown(at, family));
            }
        }
        let ranged = self
            .ranged
            .iter()
            .map(|(key, class)| (format!("ranged {key}"), class))
            .chain([("ranged_default".to_owned(), &self.ranged_default)]);
        for (at, class) in ranged {
            if !self.ranged_classes.contains_key(class) {
                return Err(unknown(at, class));
            }
        }
        for (at, set) in self
            .voices
            .kinds
            .iter()
            .chain(&self.voices.combatants)
            .map(|(key, set)| (format!("voice of {key}"), set))
            .chain([
                ("voices.heroes".to_owned(), &self.voices.heroes),
                ("voices.enemies".to_owned(), &self.voices.enemies),
            ])
        {
            if !self.voices.sets.contains_key(set) {
                return Err(unknown(at, set));
            }
        }
        for (at, set) in &self.ambience {
            for surface in &set.footsteps {
                if !self.footsteps.contains_key(surface) {
                    return Err(unknown(format!("ambience {at}"), surface));
                }
            }
            for pool in &set.one_shots {
                let [shortest, longest] = pool.every_s;
                let [quietest, loudest] = pool.gain_db;
                if !(shortest > 0.0 && shortest <= longest && quietest <= loudest) {
                    return Err(AudioManifestError::InvalidRange {
                        at: format!("ambience {at} {}", pool.sound),
                    });
                }
            }
        }
        for (at, id) in self.named_sounds() {
            if !self.sounds.contains_key(id) {
                return Err(unknown(at, id));
            }
        }
        Ok(())
    }

    fn validate_sound(&self, id: &str, sound: &Sound) -> Result<(), AudioManifestError> {
        if sound.files.is_empty() {
            return Err(AudioManifestError::InvalidFile {
                sound: id.to_owned(),
                file: String::new(),
            });
        }
        for file in &sound.files {
            let listed =
                split_file(file).is_some_and(|(source, _)| self.sources.contains_key(source));
            if !listed {
                return Err(AudioManifestError::InvalidFile {
                    sound: id.to_owned(),
                    file: file.clone(),
                });
            }
        }
        let gain_ok = sound.gain_db.is_finite() && sound.gain_db <= LOUDEST_GAIN_DB;
        let jitter_ok = (0.0..=WIDEST_PITCH_JITTER).contains(&sound.pitch_jitter);
        if !(gain_ok && jitter_ok) {
            return Err(AudioManifestError::InvalidRange {
                at: format!("sound {id}"),
            });
        }
        Ok(())
    }

    /// Every sound id the manifest names outside `sounds`, with where it is named.
    fn named_sounds(&self) -> Vec<(String, &String)> {
        let mut named: Vec<(String, &String)> = Vec::new();
        for (class, sounds) in &self.melee_classes {
            for id in [&sounds.swing, &sounds.hit, &sounds.miss] {
                named.push((format!("melee class {class}"), id));
            }
        }
        for (class, sounds) in &self.ranged_classes {
            for id in [&sounds.launch, &sounds.hit, &sounds.miss] {
                named.push((format!("ranged class {class}"), id));
            }
        }
        for (family, sounds) in &self.families {
            for id in [&sounds.cast, &sounds.impact, &sounds.area, &sounds.on] {
                named.push((format!("family {family}"), id));
            }
        }
        for (set, voices) in &self.voices.sets {
            for id in [&voices.effort, &voices.pain, &voices.down] {
                named.push((format!("voice set {set}"), id));
            }
        }
        let events = &self.events;
        for id in [
            &events.turn_start,
            &events.round_start,
            &events.death_save,
            &events.fall,
            &events.critical,
            &self.dice.throw,
            &self.dice.breath,
            &self.dice.reveal,
            &self.dice.critical,
            &self.dice.fumble,
            &self.teleport,
            &self.summon,
        ] {
            named.push(("events".to_owned(), id));
        }
        for (table, entries) in [
            ("condition", &self.conditions),
            ("call", &self.calls),
            ("footstep", &self.footsteps),
        ] {
            named.extend(
                entries
                    .iter()
                    .map(|(key, id)| (format!("{table} {key}"), id)),
            );
        }
        for (at, set) in &self.ambience {
            named.extend(
                set.beds
                    .iter()
                    .map(|bed| (format!("ambience {at}"), &bed.sound)),
            );
            named.extend(
                set.one_shots
                    .iter()
                    .map(|pool| (format!("ambience {at}"), &pool.sound)),
            );
        }
        named
    }

    /// The sounds of melee attack `attack` dealing `damage_type`: its own class, else its damage
    /// type's, else the default (`None` only in a manifest that failed `validate`).
    pub fn melee_sounds(
        &self,
        attack: Option<&str>,
        damage_type: Option<&str>,
    ) -> Option<&MeleeSounds> {
        let class = attack
            .and_then(|id| self.melee.get(id))
            .or_else(|| damage_type.and_then(|kind| self.melee_damage.get(kind)))
            .unwrap_or(&self.melee_default);
        self.melee_classes.get(class)
    }

    /// The sound family of an effect of effect family `family` dealing `damage_type`: the family
    /// itself, else its damage type's, else the default, so a blow or a spell is never silent. A
    /// manifest that passed `validate` always has it in `families`.
    pub fn sound_family<'a>(&'a self, family: &'a str, damage_type: Option<&str>) -> &'a str {
        if self.families.contains_key(family) {
            return family;
        }
        damage_type
            .and_then(|kind| self.damage_families.get(kind))
            .unwrap_or(&self.family_default)
    }

    /// The sounds of ranged attack `attack`: its own class, else the default.
    pub fn ranged_sounds(&self, attack: Option<&str>) -> Option<&RangedSounds> {
        let class = attack
            .and_then(|id| self.ranged.get(id))
            .unwrap_or(&self.ranged_default);
        self.ranged_classes.get(class)
    }

    /// The cries of combatant `id` of `kind` on `side`.
    pub fn voice_set(&self, id: &str, kind: &str, side: Side) -> Option<&VoiceSet> {
        let set = self
            .voices
            .combatants
            .get(id)
            .or_else(|| self.voices.kinds.get(kind))
            .unwrap_or(match side {
                Side::Heroes => &self.voices.heroes,
                Side::Enemies => &self.voices.enemies,
            });
        self.voices.sets.get(set)
    }

    /// Every file the manifest lists, as `<source>/<path>`.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.sounds
            .values()
            .flat_map(|sound| sound.files.iter().map(String::as_str))
    }
}
