//! The battle's rigged figures, read from their manifest (`assets/battle/models/manifest.json`,
//! served at [`crate::wire::path::MODEL_FILE`]): each character's rigged model, the standard
//! clips every character shares, the table of which clip or procedural motion each animation
//! state plays (with named fallbacks for states that have no clip yet), how fast figures walk,
//! and which characters stand for which figure art. A combatant's art comes from the sprites'
//! own lookup (`sprites::SpriteManifest::art_for`), so one table says who a combatant is
//! (planning/battle-models.md, "Drawing and driving").
use std::collections::BTreeMap;

use serde::Deserialize;

use crate::figures::heights;
use crate::wire::CreatureSize;

/// What a figure is doing, as the page reads it from the feed. Closed: the animator has a
/// trigger for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimState {
    /// Between events.
    Idle,
    /// A short move.
    Walk,
    /// A long move.
    Run,
    /// `spell_cast`.
    Cast,
    /// A melee `attack_roll` with a weapon that is not heavy.
    Melee,
    /// A melee `attack_roll` with a heavy or two-handed weapon.
    MeleeHeavy,
    /// A critical hit.
    Critical,
    /// A ranged `attack_roll` (bow, crossbow, sling, spell attacks are casts).
    Ranged,
    /// A ranged `attack_roll` with a thrown weapon.
    Thrown,
    /// The target of a missed melee attack.
    Parry,
    /// The target of a missed ranged attack.
    Dodge,
    /// `damage` taken.
    Hurt,
    /// Prone.
    Prone,
    /// At 0 hit points or unconscious.
    Down,
    Death,
}

impl AnimState {
    pub const ALL: [Self; 15] = [
        Self::Idle,
        Self::Walk,
        Self::Run,
        Self::Cast,
        Self::Melee,
        Self::MeleeHeavy,
        Self::Critical,
        Self::Ranged,
        Self::Thrown,
        Self::Parry,
        Self::Dodge,
        Self::Hurt,
        Self::Prone,
        Self::Down,
        Self::Death,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Walk => "walk",
            Self::Run => "run",
            Self::Cast => "cast",
            Self::Melee => "melee",
            Self::MeleeHeavy => "melee_heavy",
            Self::Critical => "critical",
            Self::Ranged => "ranged",
            Self::Thrown => "thrown",
            Self::Parry => "parry",
            Self::Dodge => "dodge",
            Self::Hurt => "hurt",
            Self::Prone => "prone",
            Self::Down => "down",
            Self::Death => "death",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.key() == key)
    }
}

/// A motion made in code rather than bought as a clip. Closed: the animator draws each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Procedural {
    /// The rig's own bind pose, breathing.
    Breathe,
    /// A weapon arm swung forward and down with the torso behind it, in time with the lunge.
    Strike,
    /// A short recoil of the chest and head, laid over whatever else the figure does.
    Flinch,
    /// Lying on its back on its base.
    Lie,
}

impl Procedural {
    pub fn key(self) -> &'static str {
        match self {
            Self::Breathe => "breathe",
            Self::Strike => "strike",
            Self::Flinch => "flinch",
            Self::Lie => "lie",
        }
    }
}

/// What a state plays: a clip, a procedural motion, or another state's motion (named, so the
/// fallback shows in the log).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateEntry {
    Clip(String),
    Procedural(Procedural),
    Fallback(AnimState),
}

/// A state's motion once its fallbacks are followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Motion {
    /// A standard clip, by clip id.
    Clip(String),
    Procedural(Procedural),
}

impl Motion {
    /// How the log names it: the clip id, or `procedural:<kind>`.
    pub fn log_name(&self) -> String {
        match self {
            Self::Clip(id) => id.clone(),
            Self::Procedural(kind) => format!("procedural:{}", kind.key()),
        }
    }
}

/// A state resolved through the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub motion: Motion,
    /// The states the table fell back through, the asked state first; empty when it plays its
    /// own entry.
    pub fallbacks: Vec<AnimState>,
}

/// One character (`characters.<id>`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterEntry {
    /// Its rigged model (skinned GLB) in the models folder.
    pub model: String,
    /// The species (`assets/battle/data/heights.json`) and size its hero sheet gives: it stands
    /// as tall as that species at that size ([`CharacterEntry::height_m`]).
    pub species: String,
    pub size: CreatureSize,
    /// The bone naming convention of its rig (`skeletons.json`).
    pub convention: String,
    /// Where the model came from.
    pub source: String,
}

impl CharacterEntry {
    /// How tall it stands on the battlefield, in metres: its species' height at its size
    /// (`figures::heights`), the one rule every figure kind stands by; `None` when the table
    /// lacks that species at that size (`ModelManifest::validate` refuses it).
    pub fn height_m(&self) -> Option<f32> {
        heights().species_m(&self.species, self.size)
    }
}

/// One standard clip (`clips.<id>`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipEntry {
    /// Its standard clip file (`df-rig` format) in the models folder.
    pub file: String,
    /// The rig clip it was imported from, and how.
    pub source: String,
    /// How fast it plays as an action (a cast, a strike), 1 as imported; a walk or a run plays
    /// at its figure's pace instead.
    #[serde(default = "as_imported")]
    pub speed: f32,
    /// When, in seconds of the clip as imported, its action leaves the figure (the hands thrust
    /// a spell out, the blade lands); the action's effect is timed to it. `None` for a clip with
    /// no such moment.
    #[serde(default)]
    pub release_s: Option<f32>,
    /// The part of the clip that plays, in seconds of the clip as imported: from `from_s` (its
    /// start when unset) to `to_s` (its end when unset). A bought clip longer than a turn plays
    /// only its one strongest swing.
    #[serde(default)]
    pub from_s: Option<f32>,
    #[serde(default)]
    pub to_s: Option<f32>,
    /// Whether, played as a lasting state (down, death), it holds its last frame instead of
    /// looping.
    #[serde(default)]
    pub hold: bool,
    /// How far the figure turns from what it aims at while the clip plays, in degrees added to
    /// its heading: an archer stands side-on with its bow arm (its left, -90) toward its target.
    #[serde(default)]
    pub turn_deg: f32,
}

fn as_imported() -> f32 {
    1.0
}

impl ClipEntry {
    /// The part of a clip `duration_s` long that plays, `(from, to)` in seconds as imported.
    pub fn window(&self, duration_s: f32) -> (f32, f32) {
        let from_s = self.from_s.unwrap_or(0.0).clamp(0.0, duration_s);
        let to_s = self.to_s.unwrap_or(duration_s).clamp(from_s, duration_s);
        (from_s, to_s)
    }

    /// The clip's time `played_s` seconds of clip time into its window: around the window when
    /// `looping` (and the clip does not hold), else held at its end.
    pub fn clip_time(&self, played_s: f32, duration_s: f32, looping: bool) -> f32 {
        let (from_s, to_s) = self.window(duration_s);
        let span_s = to_s - from_s;
        if looping && !self.hold && span_s > 0.0 {
            from_s + played_s.rem_euclid(span_s)
        } else {
            from_s + played_s.clamp(0.0, span_s)
        }
    }
}

/// How modelled figures move (`locomotion`).
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Locomotion {
    /// A move of this many squares or more runs; a shorter one walks.
    pub run_from_squares: usize,
    /// The shortest and longest time a modelled figure takes over one square, in
    /// milliseconds; between them its pace matches its clip so its feet do not skate.
    pub square_ms: [f64; 2],
}

/// The models manifest (see the module).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelManifest {
    /// The bone naming convention table, in the models folder.
    pub skeletons: String,
    pub characters: BTreeMap<String, CharacterEntry>,
    pub clips: BTreeMap<String, ClipEntry>,
    pub states: BTreeMap<AnimState, StateEntry>,
    pub locomotion: Locomotion,
    /// The character standing for each figure art id (`sprites.art`).
    pub art: BTreeMap<String, String>,
}

/// Why a models manifest cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelManifestError {
    /// A state has no entry, or its fallbacks never reach a motion.
    UnresolvedState { state: AnimState },
    /// A state names a clip the manifest lacks.
    UnknownClip { state: AnimState, clip: String },
    /// An art id names a character the manifest lacks.
    UnknownCharacter { art: String, character: String },
    /// A clip's speed is not above 0, its window is empty or its release is outside it.
    BadClipTiming { clip: String },
    /// A character names a species and size the heights table lacks.
    UnknownSpecies { character: String, species: String },
    /// A manifest file path is empty, absolute, contains traversal/backslashes/controls.
    BadPath { field: String, path: String },
}

impl std::fmt::Display for ModelManifestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnresolvedState { state } => {
                write!(formatter, "state {} plays nothing", state.key())
            }
            Self::UnknownClip { state, clip } => {
                write!(
                    formatter,
                    "state {} names clip {clip}, which is not listed",
                    state.key()
                )
            }
            Self::UnknownCharacter { art, character } => write!(
                formatter,
                "art {art} names character {character}, which is not listed"
            ),
            Self::BadClipTiming { clip } => write!(
                formatter,
                "clip {clip} needs a speed above 0, a window with from_s before to_s, a release \
                 inside it and a finite turn"
            ),
            Self::UnknownSpecies { character, species } => write!(
                formatter,
                "character {character} is a {species} of a size the heights table does not give"
            ),
            Self::BadPath { field, path } => {
                write!(formatter, "{field} has unsafe manifest path {path:?}")
            }
        }
    }
}

impl std::error::Error for ModelManifestError {}

/// Checks that a manifest path is strictly relative (`Component::Normal` only), with no `..`,
/// `.`, leading `/`, `\`, `:`, or control characters.
fn is_safe_manifest_path(path: &str) -> bool {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains(':')
        || path.chars().any(char::is_control)
    {
        return false;
    }
    let mut has_normal = false;
    for component in std::path::Path::new(path).components() {
        match component {
            std::path::Component::Normal(part) if !part.is_empty() => {
                has_normal = true;
            }
            _ => return false,
        }
    }
    has_normal
}

impl ModelManifest {
    /// State `state`'s motion, following its fallbacks; `None` when the table never reaches one.
    pub fn resolve(&self, state: AnimState) -> Option<Resolved> {
        let mut fallbacks = Vec::new();
        let mut current = state;
        for _ in 0..AnimState::ALL.len() {
            match self.states.get(&current)? {
                StateEntry::Clip(clip) => {
                    return Some(Resolved {
                        motion: Motion::Clip(clip.clone()),
                        fallbacks,
                    });
                }
                StateEntry::Procedural(kind) => {
                    return Some(Resolved {
                        motion: Motion::Procedural(*kind),
                        fallbacks,
                    });
                }
                StateEntry::Fallback(next) => {
                    fallbacks.push(current);
                    current = *next;
                }
            }
        }
        None
    }

    /// Checks every state plays something and every name it uses is listed.
    pub fn validate(&self) -> Result<(), ModelManifestError> {
        if !is_safe_manifest_path(&self.skeletons) {
            return Err(ModelManifestError::BadPath {
                field: "skeletons".to_owned(),
                path: self.skeletons.clone(),
            });
        }
        for state in AnimState::ALL {
            let resolved = self
                .resolve(state)
                .ok_or(ModelManifestError::UnresolvedState { state })?;
            if let Motion::Clip(clip) = resolved.motion
                && !self.clips.contains_key(&clip)
            {
                return Err(ModelManifestError::UnknownClip { state, clip });
            }
        }
        for (clip, entry) in &self.clips {
            if !is_safe_manifest_path(&entry.file) {
                return Err(ModelManifestError::BadPath {
                    field: format!("clips.{clip}.file"),
                    path: entry.file.clone(),
                });
            }
            let speed_fits = entry.speed.is_finite() && entry.speed > 0.0;
            let from_s = entry.from_s.unwrap_or(0.0);
            let to_s = entry.to_s.unwrap_or(f32::INFINITY);
            let window_fits =
                from_s.is_finite() && from_s >= 0.0 && !to_s.is_nan() && from_s < to_s;
            let release_fits = entry.release_s.is_none_or(|release_s| {
                release_s.is_finite() && (from_s..=to_s).contains(&release_s)
            });
            let turn_fits = entry.turn_deg.is_finite();
            if !speed_fits || !window_fits || !release_fits || !turn_fits {
                return Err(ModelManifestError::BadClipTiming { clip: clip.clone() });
            }
        }
        for (character, entry) in &self.characters {
            if !is_safe_manifest_path(&entry.model) {
                return Err(ModelManifestError::BadPath {
                    field: format!("characters.{character}.model"),
                    path: entry.model.clone(),
                });
            }
            if entry.height_m().is_none() {
                return Err(ModelManifestError::UnknownSpecies {
                    character: character.clone(),
                    species: entry.species.clone(),
                });
            }
        }
        for (art, character) in &self.art {
            if !self.characters.contains_key(character) {
                return Err(ModelManifestError::UnknownCharacter {
                    art: art.clone(),
                    character: character.clone(),
                });
            }
        }
        Ok(())
    }

    /// The character standing for figure art `art`.
    pub fn character_for_art(&self, art: &str) -> Option<&str> {
        self.art.get(art).map(String::as_str)
    }

    /// Every file of the models folder the manifest lists: the convention table, each model and
    /// each clip (the manifest itself is [`crate::wire::MODELS_MANIFEST_FILE`]).
    pub fn files(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.skeletons.as_str())
            .chain(self.characters.values().map(|entry| entry.model.as_str()))
            .chain(self.clips.values().map(|entry| entry.file.as_str()))
    }
}
