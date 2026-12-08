//! The battle's effect library: which look an event gets, read from the manifest
//! (`assets/battle/vfx/manifest.json`, served at [`crate::wire::path::VFX_FILE`]). A look is a
//! form (a bolt, a beam, a burst over an area, a glow round the caster, ...) shaded in a family
//! (fire, frost, lightning, ...). The manifest names both for a spell or an attack by id, and
//! otherwise a cue falls back to its damage type's family and to its kind's or area's form, so
//! every event the rules can make has a look. This module only picks looks: the host's cue says
//! what happened, and the timing and drawing are `vfx_play`'s and the page's.
use std::collections::BTreeMap;

use serde::Deserialize;

use crate::wire::{CueKind, CueView};

/// The family of a cue nothing else names one for.
pub const DEFAULT_FAMILY: &str = "arcane";
/// The most families the page's shader table holds.
pub const MAX_FAMILIES: usize = 16;

/// How an effect is drawn: its geometry and motion. Closed: the page has code for each.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// A glowing missile flying from the actor to its target, with a trail.
    Bolt,
    /// A ray held between the actor and its target.
    Beam,
    /// Several small missiles at once (Magic Missile's darts).
    Darts,
    /// A lobbed glob (a spit), arcing to its target.
    Spit,
    /// A physical missile model (arrow, quarrel, javelin, ...) on a flight arc.
    Missile,
    /// A melee blow: an arc swept before the attacker.
    Slash,
    /// A sphere's burst over its squares.
    Burst,
    Cone,
    Line,
    /// A cylinder: a column standing on its squares.
    Column,
    Cube,
    /// An emanation: a ring round its creature.
    Aura,
    /// A wall standing along its squares.
    Wall,
    /// A lasting area left on the battlefield.
    Zone,
    /// A column of light falling on the target (a save spell on a creature).
    Pillar,
    /// A glow round the caster.
    Glow,
    /// Motes rising round the target (a heal, a buff).
    Rise,
    /// A mark over a creature (a condition).
    Mark,
    Teleport,
    /// A creature or token appearing.
    Summon,
}

impl Form {
    /// The stable key of this form, as the manifest names it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Bolt => "bolt",
            Self::Beam => "beam",
            Self::Darts => "darts",
            Self::Spit => "spit",
            Self::Missile => "missile",
            Self::Slash => "slash",
            Self::Burst => "burst",
            Self::Cone => "cone",
            Self::Line => "line",
            Self::Column => "column",
            Self::Cube => "cube",
            Self::Aura => "aura",
            Self::Wall => "wall",
            Self::Zone => "zone",
            Self::Pillar => "pillar",
            Self::Glow => "glow",
            Self::Rise => "rise",
            Self::Mark => "mark",
            Self::Teleport => "teleport",
            Self::Summon => "summon",
        }
    }

    /// The form drawn over an area of the rules' `shape` (`sphere`, `cone`, ...); `None` for a
    /// shape the rules do not have.
    pub fn of_area(shape: &str) -> Option<Self> {
        Some(match shape {
            "sphere" => Self::Burst,
            "cone" => Self::Cone,
            "line" => Self::Line,
            "cylinder" => Self::Column,
            "cube" => Self::Cube,
            "emanation" => Self::Aura,
            _ => return None,
        })
    }

    /// Whether the form travels from its actor to a target.
    pub fn travels(self) -> bool {
        matches!(
            self,
            Self::Bolt | Self::Beam | Self::Darts | Self::Spit | Self::Missile
        )
    }
}

/// How a family is shaded: the shader code it runs. Closed: `vfx.wgsl` has a pattern for each.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Shader {
    /// Noise-driven flame over smoke.
    Fire,
    /// Crystal facets and glints.
    Frost,
    /// Forked arcs.
    Lightning,
    /// Pressure rings.
    Thunder,
    /// Bubbling drips.
    Acid,
    /// A drifting cloud.
    Poison,
    /// Dark tendrils.
    Necrotic,
    /// Rays of light.
    Radiant,
    /// A shimmering lattice.
    Force,
    /// Ripples.
    Psychic,
    /// Soft rising motes.
    Healing,
    /// Plain sparkles.
    Arcane,
    /// Dust and grit.
    Physical,
}

impl Shader {
    /// Its number in `vfx.wgsl`.
    pub fn index(self) -> u32 {
        match self {
            Self::Fire => 0,
            Self::Frost => 1,
            Self::Lightning => 2,
            Self::Thunder => 3,
            Self::Acid => 4,
            Self::Poison => 5,
            Self::Necrotic => 6,
            Self::Radiant => 7,
            Self::Force => 8,
            Self::Psychic => 9,
            Self::Healing => 10,
            Self::Arcane => 11,
            Self::Physical => 12,
        }
    }
}

/// A physical missile's model. Closed: `projectiles` builds each.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Model {
    Arrow,
    /// A crossbow bolt: shorter and stouter than an arrow.
    Quarrel,
    Javelin,
    /// A thrown axe or hammer, spinning end over end.
    Handaxe,
    /// A thrown dagger, spinning.
    Dagger,
    /// A sling stone or a thrown rock.
    Stone,
}

/// One family's look (`families.<id>`).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Family {
    pub shader: Shader,
    /// The hottest colour, linear RGB; may exceed 1 (it glows under the tone map).
    pub core: [f32; 3],
    /// The colour at the edges, linear RGB.
    pub edge: [f32; 3],
    /// How much the family darkens what is behind it (smoke, shadow), 0 to 1.
    #[serde(default)]
    pub shade: f32,
}

/// One form's timing and size (`forms.<form>`); every field has a default.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Timing {
    /// From the cue to the launch (a draw, a gesture), in milliseconds.
    pub windup_ms: f64,
    /// How fast it travels, metres a second; 0 for a form that does not travel.
    pub speed_mps: f32,
    /// The least and most a travel lasts, so a short shot is still seen and a long one ends.
    pub min_travel_ms: f64,
    pub max_travel_ms: f64,
    /// How long it holds once it lands (a burst, a held beam), in milliseconds.
    pub hold_ms: f64,
    /// How long it fades after its hold, in milliseconds.
    pub fade_ms: f64,
    /// How long the impact on each target lasts, in milliseconds.
    pub impact_ms: f64,
    /// Its size: a flying bolt's or dart's head, a beam's width, in metres.
    pub size_m: f32,
    /// How many missiles fly at each target (darts).
    pub count: u32,
    /// How high a lobbed missile arcs, as a share of its distance.
    pub arc_share: f32,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            windup_ms: 0.0,
            speed_mps: 0.0,
            min_travel_ms: 0.0,
            max_travel_ms: 0.0,
            hold_ms: 600.0,
            fade_ms: 400.0,
            impact_ms: 500.0,
            size_m: 0.3,
            count: 1,
            arc_share: 0.0,
        }
    }
}

/// A spell's or attack's own look (`spells.<id>`, `attacks.<id>`); what it leaves out falls back.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Entry {
    /// Its family, over its damage type's.
    pub family: Option<String>,
    /// Its form for each kind of cue it makes (`ranged`, `area`, ...), by the kind's key.
    pub forms: BTreeMap<String, Form>,
    /// Its missile model, for a physical missile.
    pub model: Option<Model>,
}

/// The effect library (`assets/battle/vfx/manifest.json`).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VfxManifest {
    pub version: u32,
    /// Each family's look, by family id.
    pub families: BTreeMap<String, Family>,
    /// The family of each damage type, by the rules' damage type id.
    pub damage_families: BTreeMap<String, String>,
    /// The family of a cue with no damage type, by its kind's key.
    pub kind_families: BTreeMap<String, String>,
    /// The form of a cue nothing else gives one, by its kind's key.
    pub kind_forms: BTreeMap<String, Form>,
    /// Each form's timing, by the form's key; a form without one takes `Timing::default()`.
    pub forms: BTreeMap<String, Timing>,
    /// Spells' own looks, by the rules' spell id.
    pub spells: BTreeMap<String, Entry>,
    /// Weapons' and stat-block actions' own looks, by the rules' attack id.
    pub attacks: BTreeMap<String, Entry>,
    /// The model of a physical missile whose attack names none.
    pub default_model: Model,
    /// The damage types a ranged attack that is no spell flies as a physical missile with (a
    /// stat block's `fiery_bolt` flies as its kind's form, in fire); an attack whose damage type
    /// is unknown flies as a missile too.
    pub missile_damage_types: Vec<String>,
    /// The family each condition is marked in, by the rules' condition id; a condition not
    /// listed shows no mark.
    pub conditions: BTreeMap<String, String>,
    /// The figures' art.
    pub sprites: crate::sprites::SpriteManifest,
}

/// The look picked for a cue.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// What it is for the logs: `spell:<id>`, `attack:<id>` (the cue's, named in the manifest or
    /// not) or `kind:<kind>`, then the form and the family (`spell:fire_bolt/bolt/fire`).
    pub recipe: String,
    pub form: Form,
    pub family: String,
    pub timing: Timing,
    /// The missile model, for `Form::Missile`.
    pub model: Option<Model>,
}

/// Why a manifest cannot be used.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManifestError {
    /// A family, damage type, kind, spell, attack or condition names a family it does not have.
    UnknownFamily { at: String, family: String },
    /// It has no family for `DEFAULT_FAMILY`, or more than `MAX_FAMILIES`.
    Families(String),
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownFamily { at, family } => {
                write!(
                    formatter,
                    "{at} names family {family}, which the manifest lacks"
                )
            }
            Self::Families(why) => write!(formatter, "the manifest's families: {why}"),
        }
    }
}

impl std::error::Error for ManifestError {}

impl VfxManifest {
    /// Checks every family the manifest names exists, so a look never lacks one.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if !self.families.contains_key(DEFAULT_FAMILY) {
            return Err(ManifestError::Families(format!("no {DEFAULT_FAMILY}")));
        }
        if self.families.len() > MAX_FAMILIES {
            return Err(ManifestError::Families(format!(
                "{} is more than {MAX_FAMILIES}",
                self.families.len()
            )));
        }
        let named =
            self.damage_families
                .iter()
                .map(|(key, family)| (format!("damage type {key}"), family))
                .chain(
                    self.kind_families
                        .iter()
                        .map(|(key, family)| (format!("kind {key}"), family)),
                )
                .chain(
                    self.conditions
                        .iter()
                        .map(|(key, family)| (format!("condition {key}"), family)),
                )
                .chain(self.spells.iter().filter_map(|(key, entry)| {
                    Some((format!("spell {key}"), entry.family.as_ref()?))
                }))
                .chain(self.attacks.iter().filter_map(|(key, entry)| {
                    Some((format!("attack {key}"), entry.family.as_ref()?))
                }));
        for (at, family) in named {
            if !self.families.contains_key(family) {
                return Err(ManifestError::UnknownFamily {
                    at,
                    family: family.clone(),
                });
            }
        }
        Ok(())
    }

    /// The families in a fixed order (by id), as the page's shader table holds them.
    pub fn family_order(&self) -> Vec<&str> {
        self.families.keys().map(String::as_str).collect()
    }

    /// The look of `cue`, whose event covered an area of `area_shape` when it has one.
    pub fn look(&self, cue: &CueView, area_shape: Option<&str>) -> Look {
        let kind = cue.kind.key();
        let spell = cue
            .spell
            .as_deref()
            .and_then(|id| Some((id, self.spells.get(id)?)));
        let attack = cue
            .attack
            .as_deref()
            .and_then(|id| Some((id, self.attacks.get(id)?)));
        let own_form = |entry: &Entry| entry.forms.get(kind).copied();
        let (source, form) = match (spell, attack) {
            (Some((id, entry)), _) if own_form(entry).is_some() => {
                (format!("spell:{id}"), own_form(entry))
            }
            (_, Some((id, entry))) if own_form(entry).is_some() => {
                (format!("attack:{id}"), own_form(entry))
            }
            _ => match (cue.spell.as_deref(), cue.attack.as_deref()) {
                (Some(id), _) => (format!("spell:{id}"), None),
                (None, Some(id)) => (format!("attack:{id}"), None),
                (None, None) => (format!("kind:{kind}"), None),
            },
        };
        let form = form
            .or_else(|| {
                matches!(cue.kind, CueKind::Area | CueKind::Zone)
                    .then(|| area_shape.and_then(Form::of_area))
                    .flatten()
            })
            .or_else(|| self.physical_missile(cue))
            .or_else(|| self.kind_forms.get(kind).copied())
            .unwrap_or(Form::Glow);
        let family = spell
            .and_then(|(_, entry)| entry.family.clone())
            .or_else(|| attack.and_then(|(_, entry)| entry.family.clone()))
            .or_else(|| self.family_of_damage(cue.damage_type.as_deref()))
            .or_else(|| {
                cue.condition
                    .as_deref()
                    .and_then(|condition| self.conditions.get(condition).cloned())
            })
            .or_else(|| self.kind_families.get(kind).cloned())
            .unwrap_or_else(|| DEFAULT_FAMILY.to_owned());
        let model = (form == Form::Missile).then(|| {
            attack
                .and_then(|(_, entry)| entry.model)
                .unwrap_or(self.default_model)
        });
        Look {
            recipe: format!("{source}/{}/{family}", form.key()),
            form,
            timing: self.forms.get(form.key()).copied().unwrap_or_default(),
            family,
            model,
        }
    }

    /// A ranged attack that is no spell, of a missile damage type or none, flies as a physical
    /// missile.
    fn physical_missile(&self, cue: &CueView) -> Option<Form> {
        let physical = cue
            .damage_type
            .as_ref()
            .is_none_or(|damage_type| self.missile_damage_types.contains(damage_type));
        (cue.kind == CueKind::Ranged && cue.spell.is_none() && physical).then_some(Form::Missile)
    }

    fn family_of_damage(&self, damage_type: Option<&str>) -> Option<String> {
        self.damage_families.get(damage_type?).cloned()
    }
}
