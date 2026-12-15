//! The battle's rigged figures, read from their manifest (`assets/battle/models/manifest.json`,
//! served at [`crate::wire::path::MODEL_FILE`]): each character's rigged model, the standard
//! clips every character shares, the table of which clip or procedural motion each animation
//! state plays (with named fallbacks for states that have no clip yet), how fast figures walk,
//! and which characters stand for which figure art. A combatant's art comes from the sprites'
//! own lookup (`sprites::SpriteManifest::art_for`), so one table says who a combatant is
//! (planning/battle-models.md, "Drawing and driving").
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::figures::heights;
use crate::wire::{CombatantVisual, CreatureSize};

/// Select the built-in rig consistently for both the rendered cast and the
/// host's motion clock. Explicit custom visuals are handled by the caller.
pub fn battle_art<'a>(id: &str, kind: &'a str, sprite: Option<&'a str>) -> Option<&'a str> {
    // The shared paper standee predates the captain's dedicated rig.
    if kind == "bandit_captain" && sprite == Some("bandit") {
        return Some(kind);
    }
    if matches!(
        sprite,
        Some(
            "maren"
                | "iris"
                | "kaelen"
                | "wren"
                | "vex"
                | "lyra"
                | "bram"
                | "goblin"
                | "bandit"
                | "skeleton"
                | "zombie"
                | "ogre"
                | "cultist"
                | "bandit_captain"
                | "assassin"
                | "berserker"
                | "knight"
        )
    ) {
        return sprite;
    }
    match id {
        // The stock opening fighter's portrait and sheet describe a dwarf.
        // Keep the generic fighter fallback for unassigned human avatars.
        "hero_fighter" if kind != "paladin" && sprite == Some("hero-1") => return Some("wren"),
        "hero_fighter" => return Some("kaelen"),
        "hero_archer" | "high_priestess_lyra" => return Some("lyra"),
        "hero_wizard" => return Some("maren"),
        "hero_cleric" => return Some("wren"),
        _ => {}
    }
    Some(match kind {
        "fighter_melee" | "fighter" | "guard" | "guard_captain" | "warrior_infantry"
        | "warrior_veteran" | "paladin" => "kaelen",
        "fighter_longbow" | "archer" | "scout" | "ranger" | "spy" | "rogue" => "lyra",
        "barbed_devil" | "wizard" | "mage" | "sorcerer" | "warlock" | "archmage" | "witch"
        | "cult_fanatic" => "maren",
        "monk" | "priest" | "cleric" | "pirate" | "acolyte" => "wren",
        "goblin" | "goblin_boss" | "goblin_warrior" | "goblin_minion" | "goblin_archer" => "goblin",
        "bandit" => "bandit",
        "cultist" | "bandit_captain" | "berserker" | "assassin" | "knight" => kind,
        "skeleton" => "skeleton",
        "zombie" => "zombie",
        "ogre" => "ogre",
        "tough" | "tough_boss" | "gladiator" | "orc" | "orc_warrior" | "pirate_captain"
        | "barbarian" => "bram",
        _ => return sprite,
    })
}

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

/// Closed SRD 5.2.1 class key used for data-driven combat animation styling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SrdClass {
    Barbarian,
    Bard,
    Cleric,
    Druid,
    Fighter,
    Monk,
    Paladin,
    Ranger,
    Rogue,
    Sorcerer,
    Warlock,
    Wizard,
}

impl SrdClass {
    pub const ALL: [Self; 12] = [
        Self::Barbarian,
        Self::Bard,
        Self::Cleric,
        Self::Druid,
        Self::Fighter,
        Self::Monk,
        Self::Paladin,
        Self::Ranger,
        Self::Rogue,
        Self::Sorcerer,
        Self::Warlock,
        Self::Wizard,
    ];

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Barbarian => "barbarian",
            Self::Bard => "bard",
            Self::Cleric => "cleric",
            Self::Druid => "druid",
            Self::Fighter => "fighter",
            Self::Monk => "monk",
            Self::Paladin => "paladin",
            Self::Ranger => "ranger",
            Self::Rogue => "rogue",
            Self::Sorcerer => "sorcerer",
            Self::Warlock => "warlock",
            Self::Wizard => "wizard",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|class| class.key().eq_ignore_ascii_case(key.trim()))
    }
}

/// Closed SRD 5.2.1 species key used for locomotion cadence and figure scaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SrdSpecies {
    Human,
    Elf,
    Dwarf,
    Halfling,
    Gnome,
    Dragonborn,
    Goliath,
    Orc,
    Tiefling,
}

impl SrdSpecies {
    pub const ALL: [Self; 9] = [
        Self::Human,
        Self::Elf,
        Self::Dwarf,
        Self::Halfling,
        Self::Gnome,
        Self::Dragonborn,
        Self::Goliath,
        Self::Orc,
        Self::Tiefling,
    ];

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Elf => "elf",
            Self::Dwarf => "dwarf",
            Self::Halfling => "halfling",
            Self::Gnome => "gnome",
            Self::Dragonborn => "dragonborn",
            Self::Goliath => "goliath",
            Self::Orc => "orc",
            Self::Tiefling => "tiefling",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|species| species.key().eq_ignore_ascii_case(key.trim()))
    }
}

/// Closed fighting-style key selecting per-style clip overrides in [`ModelManifest::styles`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimStyle {
    HeavyKnight,
    Berserker,
    Duelist,
    DualWield,
    Archer,
    Monk,
    ArcaneCaster,
    DivineCaster,
    RogueProwl,
    BardFlair,
}

impl AnimStyle {
    pub const ALL: [Self; 10] = [
        Self::HeavyKnight,
        Self::Berserker,
        Self::Duelist,
        Self::DualWield,
        Self::Archer,
        Self::Monk,
        Self::ArcaneCaster,
        Self::DivineCaster,
        Self::RogueProwl,
        Self::BardFlair,
    ];

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::HeavyKnight => "heavy_knight",
            Self::Berserker => "berserker",
            Self::Duelist => "duelist",
            Self::DualWield => "dual_wield",
            Self::Archer => "archer",
            Self::Monk => "monk",
            Self::ArcaneCaster => "arcane_caster",
            Self::DivineCaster => "divine_caster",
            Self::RogueProwl => "rogue_prowl",
            Self::BardFlair => "bard_flair",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|style| style.key().eq_ignore_ascii_case(key.trim()))
    }
}

/// Closed per-combatant animation identity consulted by [`ModelManifest::resolve_for`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AnimProfile {
    pub class_id: Option<String>,
    pub species_id: Option<String>,
    pub anim_style: Option<String>,
}

impl AnimProfile {
    /// Builds an animation profile from a combatant's closed creature `kind` and optional
    /// [`CombatantVisual`], mapping stock SRD archetypes to closed styles when `visual` omits one.
    #[must_use]
    pub fn from_combatant(kind: &str, visual: Option<&CombatantVisual>) -> Self {
        let mut class_id = visual
            .and_then(|v| v.class_id.as_deref())
            .and_then(SrdClass::from_key)
            .map(|class| class.key().to_owned());
        let mut species_id = visual
            .and_then(|v| v.species_id.as_deref())
            .and_then(SrdSpecies::from_key)
            .map(|species| species.key().to_owned());
        let mut anim_style = visual
            .and_then(|v| v.anim_style.as_deref())
            .and_then(AnimStyle::from_key)
            .map(|style| style.key().to_owned());
        if let Some((default_class, default_species, default_style)) =
            default_profile_for_kind(kind)
        {
            if class_id.is_none() {
                class_id = default_class.map(|c| c.key().to_owned());
            }
            if species_id.is_none() {
                species_id = default_species.map(|s| s.key().to_owned());
            }
            if anim_style.is_none() && class_id.is_none() {
                anim_style = default_style.map(|s| s.key().to_owned());
            } else if anim_style.is_none() && default_style.is_some() && default_class.is_none() {
                anim_style = default_style.map(|s| s.key().to_owned());
            }
        }
        Self {
            class_id,
            species_id,
            anim_style,
        }
    }

    /// Returns a copy whose `species_id` falls back to `species` when unset.
    #[must_use]
    pub fn with_species_fallback(&self, species: &str) -> Self {
        if self.species_id.is_some() {
            return self.clone();
        }
        let mut copy = self.clone();
        if let Some(species) = SrdSpecies::from_key(species) {
            copy.species_id = Some(species.key().to_owned());
        }
        copy
    }
}

/// Exact closed lookup from built-in battle creature `kind` keys to default animation profiles.
fn default_profile_for_kind(
    kind: &str,
) -> Option<(Option<SrdClass>, Option<SrdSpecies>, Option<AnimStyle>)> {
    match kind.trim() {
        "fighter" | "fighter_melee" => {
            Some((Some(SrdClass::Fighter), None, Some(AnimStyle::HeavyKnight)))
        }
        "paladin" => Some((Some(SrdClass::Paladin), None, Some(AnimStyle::HeavyKnight))),
        "barbarian" => Some((Some(SrdClass::Barbarian), None, Some(AnimStyle::Berserker))),
        "bard" => Some((Some(SrdClass::Bard), None, Some(AnimStyle::BardFlair))),
        "cleric" => Some((Some(SrdClass::Cleric), None, Some(AnimStyle::DivineCaster))),
        "druid" => Some((Some(SrdClass::Druid), None, Some(AnimStyle::DivineCaster))),
        "monk" => Some((Some(SrdClass::Monk), None, Some(AnimStyle::Monk))),
        "ranger" => Some((Some(SrdClass::Ranger), None, Some(AnimStyle::Archer))),
        "rogue" => Some((Some(SrdClass::Rogue), None, Some(AnimStyle::RogueProwl))),
        "sorcerer" => Some((
            Some(SrdClass::Sorcerer),
            None,
            Some(AnimStyle::ArcaneCaster),
        )),
        "warlock" => Some((Some(SrdClass::Warlock), None, Some(AnimStyle::ArcaneCaster))),
        "wizard" => Some((Some(SrdClass::Wizard), None, Some(AnimStyle::ArcaneCaster))),
        "knight" | "guard" | "guard_captain" | "warrior_infantry" | "warrior_veteran"
        | "hobgoblin_warrior" | "hobgoblin_captain" | "shield_guardian" | "skeleton" => {
            Some((None, None, Some(AnimStyle::HeavyKnight)))
        }
        "orc" => Some((None, Some(SrdSpecies::Orc), Some(AnimStyle::Berserker))),
        "berserker" | "tough" | "tough_boss" | "bugbear_warrior" | "gnoll_warrior" | "ogre"
        | "gladiator" | "troll" => Some((None, None, Some(AnimStyle::Berserker))),
        "bandit_captain" | "pirate_captain" | "noble" => {
            Some((None, None, Some(AnimStyle::Duelist)))
        }
        "bandit" | "pirate" | "goblin_boss" => Some((None, None, Some(AnimStyle::DualWield))),
        "scout" => Some((None, None, Some(AnimStyle::Archer))),
        "goblin" | "goblin_minion" | "kobold" | "spy" | "assassin" | "bugbear_stalker" => {
            Some((None, None, Some(AnimStyle::RogueProwl)))
        }
        "mage" | "archmage" | "cultist" => Some((None, None, Some(AnimStyle::ArcaneCaster))),
        "priest" | "priest_acolyte" | "cultist_fanatic" => {
            Some((None, None, Some(AnimStyle::DivineCaster)))
        }
        _ => None,
    }
}

/// What a state plays: a single clip, a deterministic variant clip pool, a procedural motion, or
/// another state's motion (named, so the fallback shows in the log).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateEntry {
    Clip(String),
    Clips(Vec<String>),
    Procedural(Procedural),
    Fallback(AnimState),
}

/// Per-species locomotion overrides and stride pace scaling (`species_locomotion`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeciesLocomotion {
    #[serde(default)]
    pub walk: Option<String>,
    #[serde(default)]
    pub run: Option<String>,
    #[serde(default)]
    pub idle: Option<String>,
    /// Multiplier on natural stride speed (`< 1.0` heavy/deliberate, `> 1.0` nimble); default 1.0.
    #[serde(default = "as_imported")]
    pub pace_scale: f32,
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
    /// Optional playable species (`assets/battle/data/heights.json`): when set, the figure stands
    /// as tall as that species at `size`; when omitted (monsters with no playable species), it
    /// stands at `size`'s height from `heights.json` ([`CharacterEntry::height_m`]).
    #[serde(default)]
    pub species: Option<String>,
    pub size: CreatureSize,
    /// The bone naming convention of its rig (`skeletons.json`).
    pub convention: String,
    /// Where the model came from.
    pub source: String,
}

impl CharacterEntry {
    /// How tall it stands on the battlefield, in metres: its species' height at its size when a
    /// species is named (`figures::heights`), or its size's height when omitted (monsters);
    /// `None` when a named species is missing at that size (`ModelManifest::validate` refuses it).
    pub fn height_m(&self) -> Option<f32> {
        match self.species.as_deref() {
            Some(species) => heights().species_m(species, self.size),
            None => Some(heights().size_m(self.size)),
        }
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

/// The shortest and tallest crown-to-sole height, in metres, an uploaded rig may be authored at
/// and still be read as metres (a centimetre or inch export falls outside).
const AUTHORED_METRIC_M: std::ops::RangeInclusive<f32> = 0.3..=12.0;
/// A Large or bigger creature whose upload is authored shorter than this share of its size's
/// height is scaled up to its size (a monster exported at human height).
const LARGE_AUTHORED_SHARE: f32 = 0.75;

/// How tall an uploaded custom rig stands, in metres, crown to sole: its species' height when
/// the sheet names one, else the height it was authored at (an uploaded hero is modelled at its
/// own height, as a built-in character's species height is), else its size's height
/// (`size_m`) when the upload is not in metres or is a Large or bigger creature authored at
/// human height. A size alone never shrinks an authored Medium-scale hero to a Small one: the
/// battle reports heroes' sizes coarsely, and the built-ins ignore size the same way.
pub fn custom_model_height_m(
    species_m: Option<f32>,
    size: CreatureSize,
    size_m: f32,
    authored_m: f32,
) -> f32 {
    if let Some(species_m) = species_m {
        return species_m;
    }
    let large = matches!(
        size,
        CreatureSize::Large | CreatureSize::Huge | CreatureSize::Gargantuan
    );
    let metric = authored_m.is_finite() && AUTHORED_METRIC_M.contains(&authored_m);
    if !metric || (large && authored_m < size_m * LARGE_AUTHORED_SHARE) {
        size_m
    } else {
        authored_m
    }
}

/// A step or roll can offset the standing model from its route. Once it
/// falls, only its own route and physical reaction may move it. A neighbour
/// crossing the same square cannot push the ragdoll's world anchor.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn ground_base(
    pose: crate::figures::Pose,
    route: [f32; 3],
    posed: [f32; 3],
) -> [f32; 3] {
    if pose == crate::figures::Pose::Standing {
        posed
    } else {
        route
    }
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

/// What plays a rigged figure's motion (`motions.driver`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionDriver {
    /// df-anim's motion machine over the motion database, for a figure whose rig and database
    /// clips are in; any other figure keeps the manifest's clips.
    #[default]
    Engine,
    /// The manifest's clips and procedural motions only.
    Clips,
}

impl MotionDriver {
    /// Its key in the manifest and in the page's log.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Engine => "engine",
            Self::Clips => "clips",
        }
    }
}

/// The motion engine's database and driver (`motions`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionsEntry {
    /// The motion database's index file (`df_anim::MOTION_DATABASE_FORMAT`), in the models
    /// folder; its clips are the files it names, beside it.
    pub index: String,
    #[serde(default)]
    pub driver: MotionDriver,
}

/// The models manifest (see the module).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelManifest {
    /// The bone naming convention table, in the models folder.
    pub skeletons: String,
    /// The motion database the battle's motion cues are answered from and played by; without
    /// it the battle has no cues and every figure plays the manifest's clips.
    #[serde(default)]
    pub motions: Option<MotionsEntry>,
    pub characters: BTreeMap<String, CharacterEntry>,
    pub clips: BTreeMap<String, ClipEntry>,
    pub states: BTreeMap<AnimState, StateEntry>,
    /// Per-fighting-style overrides on top of base `states`.
    #[serde(default)]
    pub styles: BTreeMap<String, BTreeMap<AnimState, StateEntry>>,
    /// Closed SRD class key -> default style key in `styles`.
    #[serde(default)]
    pub class_styles: BTreeMap<String, String>,
    /// Per-species locomotion clip overrides and pace multiplier.
    #[serde(default)]
    pub species_locomotion: BTreeMap<String, SpeciesLocomotion>,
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
    /// A class_styles entry points to a style not listed in `styles`.
    UnknownStyle { class: String, style: String },
    /// A species_locomotion entry has an out-of-range or non-finite pace_scale.
    BadSpeciesLocomotion { species: String },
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
            Self::UnknownStyle { class, style } => write!(
                formatter,
                "class {class} names style {style}, which is not listed"
            ),
            Self::BadSpeciesLocomotion { species } => write!(
                formatter,
                "species locomotion {species} needs a finite pace_scale between 0.5 and 2.0"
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
    /// State `state`'s base motion (variant 0, default profile), following its fallbacks; `None`
    /// when the table never reaches one.
    pub fn resolve(&self, state: AnimState) -> Option<Resolved> {
        self.resolve_for(&AnimProfile::default(), state, 0)
    }

    /// State `state`'s motion for `profile` at deterministic `variant_index`, following precedence:
    /// 1. Explicit `profile.anim_style` in `styles`
    /// 2. `profile.class_id` mapped via `class_styles` into `styles`
    /// 3. `profile.species_id` locomotion clip in `species_locomotion` (for Walk / Run / Idle)
    /// 4. Base `states`
    ///
    /// Variant pools (`StateEntry::Clips`) cycle deterministically via `variant_index % len`.
    pub fn resolve_for(
        &self,
        profile: &AnimProfile,
        state: AnimState,
        variant_index: u64,
    ) -> Option<Resolved> {
        let mut fallbacks = Vec::new();
        let mut current = state;
        let active_style = profile
            .anim_style
            .as_deref()
            .and_then(|style| self.styles.get(style))
            .or_else(|| {
                profile
                    .class_id
                    .as_deref()
                    .and_then(|class| self.class_styles.get(class))
                    .and_then(|style| self.styles.get(style))
            });
        let species_loco = profile
            .species_id
            .as_deref()
            .and_then(|species| self.species_locomotion.get(species));
        for _ in 0..AnimState::ALL.len() {
            if let Some(entry) = active_style.and_then(|table| table.get(&current)) {
                match self.resolve_entry(entry, variant_index)? {
                    EntryOutcome::Motion(motion) => {
                        return Some(Resolved { motion, fallbacks });
                    }
                    EntryOutcome::Fallback(next) => {
                        fallbacks.push(current);
                        current = next;
                        continue;
                    }
                }
            }
            if let Some(loco) = species_loco {
                let species_clip = match current {
                    AnimState::Walk => loco.walk.as_deref(),
                    AnimState::Run => loco.run.as_deref(),
                    AnimState::Idle => loco.idle.as_deref(),
                    _ => None,
                };
                if let Some(clip) = species_clip {
                    return Some(Resolved {
                        motion: Motion::Clip(clip.to_owned()),
                        fallbacks,
                    });
                }
            }
            let entry = self.states.get(&current)?;
            match self.resolve_entry(entry, variant_index)? {
                EntryOutcome::Motion(motion) => return Some(Resolved { motion, fallbacks }),
                EntryOutcome::Fallback(next) => {
                    fallbacks.push(current);
                    current = next;
                }
            }
        }
        None
    }

    fn resolve_entry(&self, entry: &StateEntry, variant_index: u64) -> Option<EntryOutcome> {
        match entry {
            StateEntry::Clip(clip) => Some(EntryOutcome::Motion(Motion::Clip(clip.clone()))),
            StateEntry::Clips(pool) => {
                if pool.is_empty() {
                    return None;
                }
                let index = usize::try_from(variant_index % (pool.len() as u64)).ok()?;
                Some(EntryOutcome::Motion(Motion::Clip(pool[index].clone())))
            }
            StateEntry::Procedural(kind) => Some(EntryOutcome::Motion(Motion::Procedural(*kind))),
            StateEntry::Fallback(next) => Some(EntryOutcome::Fallback(*next)),
        }
    }

    /// Locomotion stride pace multiplier for `profile` (`species_locomotion[species].pace_scale`,
    /// defaulting to `1.0`).
    #[must_use]
    pub fn pace_scale_for(&self, profile: &AnimProfile) -> f32 {
        profile
            .species_id
            .as_deref()
            .and_then(|species| self.species_locomotion.get(species))
            .map_or(1.0, |loco| loco.pace_scale)
    }

    fn validate_state_entry(
        &self,
        state: AnimState,
        entry: &StateEntry,
    ) -> Result<(), ModelManifestError> {
        match entry {
            StateEntry::Clip(clip) => {
                if !self.clips.contains_key(clip) {
                    return Err(ModelManifestError::UnknownClip {
                        state,
                        clip: clip.clone(),
                    });
                }
            }
            StateEntry::Clips(pool) => {
                if pool.is_empty() {
                    return Err(ModelManifestError::UnresolvedState { state });
                }
                for clip in pool {
                    if !self.clips.contains_key(clip) {
                        return Err(ModelManifestError::UnknownClip {
                            state,
                            clip: clip.clone(),
                        });
                    }
                }
            }
            StateEntry::Procedural(_) | StateEntry::Fallback(_) => {}
        }
        Ok(())
    }

    /// Checks every state plays something and every name it uses is listed.
    pub fn validate(&self) -> Result<(), ModelManifestError> {
        if !is_safe_manifest_path(&self.skeletons) {
            return Err(ModelManifestError::BadPath {
                field: "skeletons".to_owned(),
                path: self.skeletons.clone(),
            });
        }
        if let Some(motions) = &self.motions
            && !is_safe_manifest_path(&motions.index)
        {
            return Err(ModelManifestError::BadPath {
                field: "motions.index".to_owned(),
                path: motions.index.clone(),
            });
        }
        for (&state, entry) in &self.states {
            self.validate_state_entry(state, entry)?;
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
        for (style_key, overrides) in &self.styles {
            let profile = AnimProfile {
                anim_style: Some(style_key.clone()),
                ..AnimProfile::default()
            };
            for (&state, entry) in overrides {
                self.validate_state_entry(state, entry)?;
                self.resolve_for(&profile, state, 0)
                    .ok_or(ModelManifestError::UnresolvedState { state })?;
            }
        }
        for (class_key, style_key) in &self.class_styles {
            if !self.styles.contains_key(style_key) {
                return Err(ModelManifestError::UnknownStyle {
                    class: class_key.clone(),
                    style: style_key.clone(),
                });
            }
        }
        for (species_key, loco) in &self.species_locomotion {
            if !loco.pace_scale.is_finite() || !(0.5..=2.0).contains(&loco.pace_scale) {
                return Err(ModelManifestError::BadSpeciesLocomotion {
                    species: species_key.clone(),
                });
            }
            for (state, clip_opt) in [
                (AnimState::Walk, loco.walk.as_deref()),
                (AnimState::Run, loco.run.as_deref()),
                (AnimState::Idle, loco.idle.as_deref()),
            ] {
                if let Some(clip) = clip_opt
                    && !self.clips.contains_key(clip)
                {
                    return Err(ModelManifestError::UnknownClip {
                        state,
                        clip: clip.to_owned(),
                    });
                }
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
                    species: entry.species.clone().unwrap_or_default(),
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

    /// Every file of the models folder the manifest lists: the convention table, the motion
    /// database's index, each model and each clip (the manifest itself is
    /// [`crate::wire::MODELS_MANIFEST_FILE`]; the motion database's clips are the index's to
    /// list).
    pub fn files(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.skeletons.as_str())
            .chain(self.motions.iter().map(|motions| motions.index.as_str()))
            .chain(self.characters.values().map(|entry| entry.model.as_str()))
            .chain(self.clips.values().map(|entry| entry.file.as_str()))
    }
}

enum EntryOutcome {
    Motion(Motion),
    Fallback(AnimState),
}
