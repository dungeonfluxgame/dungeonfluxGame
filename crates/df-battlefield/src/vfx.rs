//! The battle's effect library: which look an event gets, read from the manifest
//! (`assets/battle/vfx/manifest.json`, served at [`crate::wire::path::VFX_FILE`]). A look is a
//! form (a bolt, a beam, a burst over an area, a glow round the caster, a swing trail, ...)
//! shaded in a family (fire, frost, lightning, ...), with the strike it lands with (a flare, a
//! cut, a puncture, a shock). The manifest names them for every spell, attack and class feature
//! the rules have, by id (a coverage test keeps it whole), and otherwise a cue falls back to its
//! damage type's family and to its kind's or area's form, so every event has a look. This module
//! only picks looks: the host's cue says what happened, and the timing and drawing are
//! `vfx_play`'s and the page's.
use std::collections::BTreeMap;

use serde::Deserialize;

use crate::wire::{CueKind, CueView};

/// The family of a cue nothing else names one for.
pub const DEFAULT_FAMILY: &str = "arcane";
/// The most families the page's shader table holds (`vfx.wgsl`'s `Stage::families`).
pub const MAX_FAMILIES: usize = 32;

/// How an effect is drawn: its geometry and motion. Closed: the page has code for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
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
    /// A cutting blow: a swing trail swept along the weapon's arc into the target.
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
    /// Lightning leaping from the actor to its first target and on from each to the next.
    Chain,
    /// A breath billowing out from the actor over its area (a dragon's, a hound's).
    Breath,
    /// A shaft of light striking down on the target, a sigil burning on the floor under it.
    Smite,
    /// Smoke billowing up round the target, darkening it.
    Smoke,
    /// A shell of light closing round the creature.
    Ward,
    /// A thrust: a straight streak driven from the attacker's hand into its target.
    Thrust,
    /// A crushing blow: an overhead arc coming down, a shock spreading on the floor.
    Smash,
    /// Three parallel rakes torn across the target.
    Claw,
    /// Jaws snapping shut on the target.
    Bite,
}

impl Form {
    /// Physical swing forms that can also accent an existing contact.
    pub fn is_strike(self) -> bool {
        matches!(
            self,
            Self::Slash | Self::Thrust | Self::Smash | Self::Claw | Self::Bite
        )
    }

    /// Every form, in the manifest's order.
    pub const ALL: [Self; 29] = [
        Self::Bolt,
        Self::Beam,
        Self::Darts,
        Self::Spit,
        Self::Missile,
        Self::Slash,
        Self::Burst,
        Self::Cone,
        Self::Line,
        Self::Column,
        Self::Cube,
        Self::Aura,
        Self::Wall,
        Self::Zone,
        Self::Pillar,
        Self::Glow,
        Self::Rise,
        Self::Mark,
        Self::Teleport,
        Self::Summon,
        Self::Chain,
        Self::Breath,
        Self::Smite,
        Self::Smoke,
        Self::Ward,
        Self::Thrust,
        Self::Smash,
        Self::Claw,
        Self::Bite,
    ];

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
            Self::Chain => "chain",
            Self::Breath => "breath",
            Self::Smite => "smite",
            Self::Smoke => "smoke",
            Self::Ward => "ward",
            Self::Thrust => "thrust",
            Self::Smash => "smash",
            Self::Claw => "claw",
            Self::Bite => "bite",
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
            Self::Bolt | Self::Beam | Self::Darts | Self::Spit | Self::Missile | Self::Chain
        )
    }

    /// Whether the form is a melee blow, swung from the attacker's weapon hand.
    pub fn is_blow(self) -> bool {
        matches!(
            self,
            Self::Slash | Self::Thrust | Self::Smash | Self::Claw | Self::Bite
        )
    }
}

/// How a hit strikes where it lands. Closed: `vfx.wgsl` has a mask for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Impact {
    /// A flare in the family's pattern (spells and the elements).
    #[default]
    Flare,
    /// Crossed cuts (slashing).
    Cut,
    /// A sharp star of spikes (piercing).
    Puncture,
    /// A shock ring crumpling outward, with cracks (bludgeoning).
    Shock,
}

impl Impact {
    /// The stable key of this strike, as the manifest names it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Flare => "flare",
            Self::Cut => "cut",
            Self::Puncture => "puncture",
            Self::Shock => "shock",
        }
    }
}

/// How a family is shaded: the shader code it runs. Closed: `vfx.wgsl` has a pattern for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Deserialize)]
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
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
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

/// A spell's, attack's or class feature's own look (`spells.<id>`, `attacks.<id>`,
/// `features.<id>`); what it leaves out falls back.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Entry {
    /// Its family, over its damage type's.
    pub family: Option<String>,
    /// Its form for each kind of cue it makes (`ranged`, `area`, ...), by the kind's key.
    pub forms: BTreeMap<String, Form>,
    /// Its missile model, for a physical missile.
    pub model: Option<Model>,
    /// The strike it lands with, over its damage type's.
    pub impact: Option<Impact>,
    /// The family of a second damage it deals on a hit (a hell hound's bite burns), flared over
    /// its strike.
    pub rider: Option<String>,
}

/// The effect library (`assets/battle/vfx/manifest.json`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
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
    /// Class and species features' own looks, by the rules' event name (`rage`, `sneak_attack`).
    #[serde(default)]
    pub features: BTreeMap<String, Entry>,
    /// The strike of each damage type, by the rules' damage type id; another strikes as a flare.
    #[serde(default)]
    pub damage_impacts: BTreeMap<String, Impact>,
    /// The model of a physical missile whose attack names none.
    pub default_model: Model,
    /// The damage types a ranged attack that is no spell flies as a physical missile with (a
    /// stat block's `fiery_bolt` flies as its kind's form, in fire); an attack whose damage type
    /// is unknown flies as a missile too.
    pub missile_damage_types: Vec<String>,
    /// The family each condition is marked in, by the rules' condition id; a condition not
    /// listed shows no mark.
    pub conditions: BTreeMap<String, String>,
    /// The look a modelled figure wears on its body for each condition, by the rules' condition
    /// id, in the condition's family colour (`conditions`); a condition not listed wears none.
    #[serde(default)]
    pub body_looks: BTreeMap<String, crate::status::BodyLook>,
    /// The figures' art.
    pub sprites: crate::sprites::SpriteManifest,
}

/// The look picked for a cue.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    /// What it is for the logs: `spell:<id>`, `attack:<id>`, `feature:<id>` (the cue's, named in
    /// the manifest or not) or `kind:<kind>`, then the form and the family
    /// (`spell:fire_bolt/bolt/fire`).
    pub recipe: String,
    pub form: Form,
    pub family: String,
    pub timing: Timing,
    /// The missile model, for `Form::Missile`.
    pub model: Option<Model>,
    /// The strike it lands with.
    pub impact: Impact,
    /// The family of its rider's flare, when it has one.
    pub rider: Option<String>,
}

/// Why a manifest cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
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
                }))
                .chain(self.features.iter().filter_map(|(key, entry)| {
                    Some((format!("feature {key}"), entry.family.as_ref()?))
                }))
                .chain(
                    [
                        ("spell", &self.spells),
                        ("attack", &self.attacks),
                        ("feature", &self.features),
                    ]
                    .into_iter()
                    .flat_map(|(what, table)| {
                        table.iter().filter_map(move |(key, entry)| {
                            Some((format!("{what} {key}'s rider"), entry.rider.as_ref()?))
                        })
                    }),
                );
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
        // What the cue names, in order: its spell, its attack, its feature, each with its entry
        // when the manifest has one.
        let named: Vec<(&str, &str, Option<&Entry>)> = [
            ("spell", cue.spell.as_deref(), &self.spells),
            ("attack", cue.attack.as_deref(), &self.attacks),
            ("feature", cue.feature.as_deref(), &self.features),
        ]
        .into_iter()
        .filter_map(|(what, id, table)| Some((what, id?, table.get(id?))))
        .collect();
        let entries = || named.iter().filter_map(|(_, _, entry)| *entry);
        let own = named.iter().find_map(|(what, id, entry)| {
            Some((format!("{what}:{id}"), (*entry)?.forms.get(kind).copied()?))
        });
        let source = own
            .as_ref()
            .map(|(source, _)| source.clone())
            .or_else(|| named.first().map(|(what, id, _)| format!("{what}:{id}")))
            .unwrap_or_else(|| format!("kind:{kind}"));
        let attack = cue.attack.as_deref().and_then(|id| self.attacks.get(id));
        let form = own
            .map(|(_, form)| form)
            .or_else(|| {
                matches!(cue.kind, CueKind::Area | CueKind::Zone)
                    .then(|| area_shape.and_then(Form::of_area))
                    .flatten()
            })
            .or_else(|| self.physical_missile(cue))
            .or_else(|| self.kind_forms.get(kind).copied())
            .unwrap_or(Form::Glow);
        let family = entries()
            .find_map(|entry| entry.family.clone())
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
                .and_then(|entry| entry.model)
                .unwrap_or(self.default_model)
        });
        let impact = entries()
            .find_map(|entry| entry.impact)
            .or_else(|| {
                cue.damage_type
                    .as_deref()
                    .and_then(|damage_type| self.damage_impacts.get(damage_type).copied())
            })
            .unwrap_or_default();
        Look {
            recipe: format!("{source}/{}/{family}", form.key()),
            form,
            timing: self.forms.get(form.key()).copied().unwrap_or_default(),
            family,
            model,
            impact,
            rider: entries().find_map(|entry| entry.rider.clone()),
        }
    }

    /// A feature's `look` as delivered by an attack of kind `by`: a strike accent (a thrust,
    /// slash, smash, claw or bite) rides a ranged attack as a glowing bolt to the target, landing
    /// as the missile does; on a melee attack it stays the swing it is. Any other look (a smite's
    /// shaft, a rise) stays as it is.
    pub fn delivered(&self, look: Look, by: CueKind) -> Look {
        if by != CueKind::Ranged || !look.form.is_strike() {
            return look;
        }
        let form = Form::Bolt;
        let source = look.recipe.split('/').next().unwrap_or_default();
        Look {
            recipe: format!("{source}/{}/{}", form.key(), look.family),
            form,
            timing: self.forms.get(form.key()).copied().unwrap_or_default(),
            model: None,
            ..look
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
