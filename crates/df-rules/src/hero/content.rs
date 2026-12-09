//! The class, kit, background and species rows of the SRD ruleset, read from their content files
//! (`content/srd-5.2.1/{classes,kits,backgrounds,species}.json`).
//!
//! Owns the files' shapes, the typed refusals (`HeroContentError`) and the checked rows
//! (`HeroContent`) that `catalog` and `species` answer from. A file is refused whole when a row
//! names an id the rules do not have, repeats an id, leaves a class without a row or a kit, or
//! names a spell the spell file lacks. Never does: read a file (`srd::Ruleset::from_texts` is
//! handed the texts), derive a number or decide a choice; the algorithms and validation stay in
//! the rules.
use std::collections::BTreeSet;

use serde::Deserialize;

use super::catalog::{
    Armor, ArmorTraining, BackgroundTool, CHOSEN_TOOL_GEAR, ClassCasting, ClassTools,
    HeroBackground, HeroClass, Kit, SrdBackground, Tool, Weapon, WeaponTraining,
};
use super::choices::{CANTRIPS, CLASS_SKILLS, PREPARED};
use crate::local_journey::{HeroSpecies, OriginFeat};
use crate::roll::{Ability, DieSize, Skill};
use crate::spells::SpellFacts;
use crate::srd::SrdTexts;

/// The content file a refusal is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeroFile {
    Classes,
    Kits,
    Backgrounds,
    Species,
}

impl HeroFile {
    fn name(self) -> &'static str {
        match self {
            Self::Classes => "class",
            Self::Kits => "kit",
            Self::Backgrounds => "background",
            Self::Species => "species",
        }
    }
}

/// Why a class, kit, background or species file is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeroContentError {
    /// The text is not the file's JSON shape.
    Unreadable { file: HeroFile, detail: String },
    /// A row names an id (of a class, ability, skill, weapon, armor, tool, feat, spell or group)
    /// the rules do not have.
    UnknownId {
        file: HeroFile,
        row: String,
        field: &'static str,
        id: String,
    },
    /// A row's id appears twice.
    DuplicateRow { file: HeroFile, row: String },
    /// The rules need a row for this id and the file has none.
    MissingRow { file: HeroFile, row: String },
    /// A row's number cannot be (a skill count above its skill list, a class with no kit).
    InvalidRow {
        file: HeroFile,
        row: String,
        field: &'static str,
    },
}

impl std::fmt::Display for HeroContentError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable { file, detail } => {
                write!(
                    formatter,
                    "the {} file is not readable: {detail}",
                    file.name()
                )
            }
            Self::UnknownId {
                file,
                row,
                field,
                id,
            } => write!(
                formatter,
                "{} row {row} names the unknown {field} \"{id}\"",
                file.name()
            ),
            Self::DuplicateRow { file, row } => {
                write!(formatter, "{} row {row} appears twice", file.name())
            }
            Self::MissingRow { file, row } => {
                write!(formatter, "the {} file has no row for {row}", file.name())
            }
            Self::InvalidRow { file, row, field } => {
                write!(
                    formatter,
                    "{} row {row} has an invalid {field}",
                    file.name()
                )
            }
        }
    }
}

impl std::error::Error for HeroContentError {}

/// A class's checked level 1 row.
#[derive(Debug)]
pub(crate) struct ClassRow {
    /// The printed SRD 5.2.1 page of the class.
    pub(crate) page: u16,
    pub(crate) hit_die: DieSize,
    /// The two saving throws the class is proficient in.
    pub(crate) saving_throws: [Ability; 2],
    /// How many skills the build picks of `skills`; never above the build's four class slots.
    pub(crate) skill_count: usize,
    /// The skills the class may pick from.
    pub(crate) skills: &'static [Skill],
    pub(crate) armor: ArmorTraining,
    pub(crate) weapons: WeaponTraining,
    /// The tool proficiencies the class grants or asks a pick for.
    pub(crate) tools: ClassTools,
    /// The names of the level 1 features the class prints (shown, never decided from).
    pub(crate) features: &'static [&'static str],
    /// The class's row of the standard array, Strength to Charisma.
    pub(crate) suggested_array: [u8; 6],
    /// How many kinds of weapon the class masters at level 1 (at most three).
    pub(crate) mastery_count: usize,
    /// How the class casts at level 1; none for a class that casts nothing then.
    pub(crate) casting: Option<ClassCasting>,
    /// The starting equipment choices in table order, each by its id in the kits file.
    pub(crate) kits: &'static [Kit],
}

/// A lineage's checked row: the cantrips it teaches and the traits play does not apply yet.
#[derive(Debug)]
pub(crate) struct LineageRow {
    /// The species choice group the lineage is an option of (`elven-lineage`).
    pub(crate) group: String,
    /// The option id of the lineage in that group (`high-elf`).
    pub(crate) id: String,
    /// The cantrip ids the lineage teaches.
    pub(crate) cantrips: &'static [&'static str],
    /// The lineage's traits the table does not apply yet, worded as the sheet shows them.
    pub(crate) not_in_play: &'static [&'static str],
}

/// A species' checked row.
#[derive(Debug)]
pub(crate) struct SpeciesRow {
    /// The cantrip ids every member of the species knows.
    pub(crate) cantrips: &'static [&'static str],
    /// The species' traits the table does not apply yet, worded as the sheet shows them.
    pub(crate) not_in_play: &'static [&'static str],
    /// One row for each lineage, legacy or ancestry the species offers that teaches or marks
    /// something; every offered one of a lineage group must have its row.
    pub(crate) lineages: Vec<LineageRow>,
}

/// Every checked row of the hero content files.
#[derive(Debug)]
pub(crate) struct HeroContent {
    /// In `HeroClass::ALL` order.
    classes: Vec<ClassRow>,
    backgrounds: Vec<(HeroBackground, SrdBackground)>,
    background_gold_gp: u32,
    /// In `HeroSpecies::ALL` order.
    species: Vec<SpeciesRow>,
}

impl HeroContent {
    pub(crate) fn class(&self, class: HeroClass) -> &ClassRow {
        &self.classes[class as usize]
    }

    pub(crate) fn background(&self, background: HeroBackground) -> Option<SrdBackground> {
        self.backgrounds
            .iter()
            .find(|(held, _)| *held == background)
            .map(|(_, row)| *row)
    }

    pub(crate) fn background_gold_gp(&self) -> u32 {
        self.background_gold_gp
    }

    pub(crate) fn species(&self, species: HeroSpecies) -> &SpeciesRow {
        &self.species[species as usize]
    }

    /// Reads and checks the four hero files; `spells` is the spell catalog they name spells in.
    pub(crate) fn read(texts: &SrdTexts, spells: &[SpellFacts]) -> Result<Self, HeroContentError> {
        let mut kits = read_kits(&texts.kits)?;
        let classes = read_classes(&texts.classes, &mut kits, spells)?;
        let (backgrounds, background_gold_gp) = read_backgrounds(&texts.backgrounds)?;
        let species = read_species(&texts.species, spells)?;
        Ok(Self {
            classes,
            backgrounds,
            background_gold_gp,
            species,
        })
    }
}

fn parse<'a, T: Deserialize<'a>>(file: HeroFile, text: &'a str) -> Result<T, HeroContentError> {
    serde_json::from_str(text).map_err(|error| HeroContentError::Unreadable {
        file,
        detail: error.to_string(),
    })
}

fn unknown(file: HeroFile, row: &str, field: &'static str, id: &str) -> HeroContentError {
    HeroContentError::UnknownId {
        file,
        row: row.to_owned(),
        field,
        id: id.to_owned(),
    }
}

fn kept<T>(items: Vec<T>) -> &'static [T] {
    Box::leak(items.into_boxed_slice())
}

fn kept_text(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

fn ability(file: HeroFile, row: &str, id: &str) -> Result<Ability, HeroContentError> {
    Ability::from_key(id).ok_or_else(|| unknown(file, row, "ability", id))
}

fn skill(file: HeroFile, row: &str, id: &str) -> Result<Skill, HeroContentError> {
    Skill::from_key(id).ok_or_else(|| unknown(file, row, "skill", id))
}

fn tool(file: HeroFile, row: &str, id: &str) -> Result<Tool, HeroContentError> {
    Tool::from_key(id).ok_or_else(|| unknown(file, row, "tool", id))
}

fn spell_id(
    file: HeroFile,
    row: &str,
    field: &'static str,
    spells: &[SpellFacts],
    id: &str,
) -> Result<&'static str, HeroContentError> {
    spells
        .iter()
        .find(|spell| spell.id == id)
        .map(|spell| spell.id)
        .ok_or_else(|| unknown(file, row, field, id))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WeaponCount {
    id: String,
    count: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GearRow {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    chosen_tool: bool,
    count: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KitRow {
    #[serde(default)]
    id: String,
    #[serde(default)]
    armor: Option<String>,
    #[serde(default)]
    shield: bool,
    #[serde(default)]
    weapons: Vec<WeaponCount>,
    #[serde(default)]
    gear: Vec<GearRow>,
    gold_gp: u32,
}

impl KitRow {
    fn into_kit(self, file: HeroFile, owner: &str) -> Result<Kit, HeroContentError> {
        let armor = match self.armor {
            None => None,
            Some(id) => {
                Some(Armor::from_key(&id).ok_or_else(|| unknown(file, owner, "armor", &id))?)
            }
        };
        let weapons = self
            .weapons
            .into_iter()
            .map(|row| {
                Weapon::from_id(&row.id)
                    .map(|weapon| (weapon, row.count))
                    .ok_or_else(|| unknown(file, owner, "weapon", &row.id))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let gear = self
            .gear
            .into_iter()
            .map(|row| match (row.name, row.chosen_tool) {
                (Some(name), false) if !name.trim().is_empty() => Ok((kept_text(name), row.count)),
                (None, true) => Ok((CHOSEN_TOOL_GEAR, row.count)),
                _ => Err(HeroContentError::InvalidRow {
                    file,
                    row: owner.to_owned(),
                    field: "gear",
                }),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Kit {
            id: kept_text(self.id),
            armor,
            shield: self.shield,
            weapons: kept(weapons),
            gear: kept(gear),
            gold_gp: self.gold_gp,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClassKitsRow {
    class_id: String,
    kits: Vec<KitRow>,
}

/// `kits.json`: `content`, `source` and `revision` (the pinned source), then `classes`, one row for
/// each class: `class_id` and `kits`, its starting equipment choices in table order. A kit has an
/// `id` (`a`, `b`, `c`: the id a build's pick names), `armor` (an armor key or null), `shield`,
/// `weapons` (`id` and `count`), `gear` (a `name` and `count`, or `chosen_tool` for the tool the
/// build picks) and `gold_gp`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KitFile {
    #[serde(rename = "content")]
    _content: String,
    #[serde(rename = "source")]
    _source: String,
    #[serde(rename = "revision")]
    _revision: u32,
    classes: Vec<ClassKitsRow>,
}

/// The kits of every class, in `HeroClass::ALL` order.
fn read_kits(text: &str) -> Result<Vec<Option<&'static [Kit]>>, HeroContentError> {
    let file: KitFile = parse(HeroFile::Kits, text)?;
    let mut held: Vec<Option<&'static [Kit]>> = vec![None; HeroClass::ALL.len()];
    for row in file.classes {
        let class = HeroClass::from_key(&row.class_id)
            .ok_or_else(|| unknown(HeroFile::Kits, &row.class_id, "class", &row.class_id))?;
        if held[class as usize].is_some() {
            return Err(HeroContentError::DuplicateRow {
                file: HeroFile::Kits,
                row: row.class_id,
            });
        }
        if row.kits.is_empty() {
            return Err(HeroContentError::InvalidRow {
                file: HeroFile::Kits,
                row: row.class_id,
                field: "kits",
            });
        }
        let mut seen = BTreeSet::new();
        let mut kits = Vec::new();
        for kit in row.kits {
            if kit.id.is_empty() || !seen.insert(kit.id.clone()) {
                return Err(HeroContentError::InvalidRow {
                    file: HeroFile::Kits,
                    row: row.class_id,
                    field: "id",
                });
            }
            if kit.gold_gp > MOST_GOLD_GP {
                return Err(HeroContentError::InvalidRow {
                    file: HeroFile::Kits,
                    row: row.class_id,
                    field: "gold_gp",
                });
            }
            kits.push(kit.into_kit(HeroFile::Kits, &row.class_id)?);
        }
        held[class as usize] = Some(kept(kits));
    }
    Ok(held)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CastingRow {
    ability: String,
    cantrips: u8,
    prepared: u8,
    slot_level: u8,
    slot_count: u8,
    pact: bool,
    spellbook: bool,
    always_prepared: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClassRowFile {
    id: String,
    page: u16,
    hit_die: String,
    saving_throws: [String; 2],
    skill_count: usize,
    skills: Vec<String>,
    armor: Vec<String>,
    weapons: WeaponTraining,
    tools: ToolsKind,
    #[serde(default)]
    tool: Option<String>,
    features: Vec<String>,
    suggested_array: [u8; 6],
    mastery_count: usize,
    casting: Option<CastingRow>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ToolsKind {
    None,
    Fixed,
    ThreeInstruments,
    ArtisanOrInstrument,
}

/// `classes.json`: `content`, `source` and `revision`, then `classes`, one row for each class: its
/// `id`, `page`, `hit_die`, two `saving_throws`, `skill_count` of the listed `skills`, `armor` and
/// `weapons` training, `tools` (and `tool`), the `features` it names, a `suggested_array`, its
/// `mastery_count` and, for a caster, `casting`: `ability`, `cantrips`, `prepared`, `slot_level`,
/// `slot_count`, `pact`, `spellbook` and `always_prepared` spell ids. Counts must fit the slots the
/// build has (four cantrips, four prepared spells, four class skills, three masteries).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClassFile {
    #[serde(rename = "content")]
    _content: String,
    #[serde(rename = "source")]
    _source: String,
    #[serde(rename = "revision")]
    _revision: u32,
    classes: Vec<ClassRowFile>,
}

/// The most gold a kit or a background's gold choice may hold: far above any SRD choice, and small
/// enough that sums of gold never overflow.
const MOST_GOLD_GP: u32 = 1_000_000;

/// The most Weapon Mastery slots a build has (`slots::WEAPON_MASTERY`).
const MOST_MASTERIES: usize = 3;

fn read_classes(
    text: &str,
    kits: &mut [Option<&'static [Kit]>],
    spells: &[SpellFacts],
) -> Result<Vec<ClassRow>, HeroContentError> {
    let file: ClassFile = parse(HeroFile::Classes, text)?;
    let mut rows: Vec<Option<ClassRow>> = HeroClass::ALL.iter().map(|_| None).collect();
    for row in file.classes {
        let class = HeroClass::from_key(&row.id)
            .ok_or_else(|| unknown(HeroFile::Classes, &row.id, "class", &row.id))?;
        if rows[class as usize].is_some() {
            return Err(HeroContentError::DuplicateRow {
                file: HeroFile::Classes,
                row: row.id,
            });
        }
        let id = row.id.clone();
        let invalid = |field: &'static str| HeroContentError::InvalidRow {
            file: HeroFile::Classes,
            row: id.clone(),
            field,
        };
        let hit_die = DieSize::from_key(&row.hit_die)
            .ok_or_else(|| unknown(HeroFile::Classes, &id, "hit_die", &row.hit_die))?;
        let [first, second] = &row.saving_throws;
        let saving_throws = [
            ability(HeroFile::Classes, &id, first)?,
            ability(HeroFile::Classes, &id, second)?,
        ];
        let skills = row
            .skills
            .iter()
            .map(|key| skill(HeroFile::Classes, &id, key))
            .collect::<Result<Vec<_>, _>>()?;
        if row.skill_count == 0
            || row.skill_count > skills.len()
            || row.skill_count > CLASS_SKILLS.len()
        {
            return Err(invalid("skill_count"));
        }
        let mut armor = ArmorTraining {
            light: false,
            medium: false,
            heavy: false,
            shields: false,
        };
        for kind in &row.armor {
            match kind.as_str() {
                "light" => armor.light = true,
                "medium" => armor.medium = true,
                "heavy" => armor.heavy = true,
                "shields" => armor.shields = true,
                other => return Err(unknown(HeroFile::Classes, &id, "armor", other)),
            }
        }
        let tools = match (row.tools, row.tool.as_deref()) {
            (ToolsKind::None, None) => ClassTools::None,
            (ToolsKind::ThreeInstruments, None) => ClassTools::ThreeInstruments,
            (ToolsKind::ArtisanOrInstrument, None) => ClassTools::ArtisanOrInstrument,
            (ToolsKind::Fixed, Some(key)) => ClassTools::Fixed(tool(HeroFile::Classes, &id, key)?),
            _ => return Err(invalid("tool")),
        };
        if row.mastery_count > MOST_MASTERIES {
            return Err(invalid("mastery_count"));
        }
        if row.features.iter().any(|feature| feature.trim().is_empty()) {
            return Err(invalid("features"));
        }
        let casting = row
            .casting
            .map(|casting| read_casting(&id, casting, spells))
            .transpose()?;
        let kits = kits[class as usize]
            .take()
            .ok_or_else(|| HeroContentError::MissingRow {
                file: HeroFile::Kits,
                row: id.clone(),
            })?;
        rows[class as usize] = Some(ClassRow {
            page: row.page,
            hit_die,
            saving_throws,
            skill_count: row.skill_count,
            skills: kept(skills),
            armor,
            weapons: row.weapons,
            tools,
            features: kept(row.features.into_iter().map(kept_text).collect()),
            suggested_array: row.suggested_array,
            mastery_count: row.mastery_count,
            casting,
            kits,
        });
    }
    rows.into_iter()
        .zip(HeroClass::ALL)
        .map(|(row, class)| {
            row.ok_or_else(|| HeroContentError::MissingRow {
                file: HeroFile::Classes,
                row: class.key().to_owned(),
            })
        })
        .collect()
}

fn read_casting(
    class: &str,
    row: CastingRow,
    spells: &[SpellFacts],
) -> Result<ClassCasting, HeroContentError> {
    let always_prepared = row
        .always_prepared
        .iter()
        .map(|id| spell_id(HeroFile::Classes, class, "always_prepared", spells, id))
        .collect::<Result<Vec<_>, _>>()?;
    // Level 1 slots and the casting kind come from the SRD's fixed tables, never from the file's
    // own `pact` bit: two level 1 slots for a class that casts with them, one for the Warlock's
    // Pact Magic, and only the Warlock casts with Pact Magic and only the Wizard keeps a
    // spellbook (SRD pp. 33-77).
    let warlock = class == "warlock";
    let expected_slots = if warlock { 1 } else { 2 };
    if row.slot_level != 1
        || row.slot_count != expected_slots
        || row.pact != warlock
        || row.spellbook != (class == "wizard")
    {
        return Err(HeroContentError::InvalidRow {
            file: HeroFile::Classes,
            row: class.to_owned(),
            field: "slots",
        });
    }
    // The build asks for a slot for each cantrip (and one more for a sacred order) and each
    // prepared spell: the counts must fit the slots the build has.
    let fits = |field: &'static str, fits: bool| {
        if fits {
            Ok(())
        } else {
            Err(HeroContentError::InvalidRow {
                file: HeroFile::Classes,
                row: class.to_owned(),
                field,
            })
        }
    };
    let order_cantrip = usize::from(matches!(class, "cleric" | "druid"));
    fits(
        "cantrips",
        usize::from(row.cantrips) + order_cantrip <= CANTRIPS.len(),
    )?;
    fits("prepared", usize::from(row.prepared) <= PREPARED.len())?;
    Ok(ClassCasting {
        ability: ability(HeroFile::Classes, class, &row.ability)?,
        cantrips: row.cantrips,
        prepared: row.prepared,
        slot_level: row.slot_level,
        slot_count: row.slot_count,
        pact: row.pact,
        spellbook: row.spellbook,
        always_prepared: kept(always_prepared),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackgroundRow {
    id: String,
    abilities: [String; 3],
    feat: String,
    feat_list: Option<String>,
    skills: [String; 2],
    tool: String,
    kit: KitRow,
}

/// `backgrounds.json`: `content`, `source` and `revision`, `gold_choice_b_gp` (the gold of
/// equipment choice B) and `backgrounds`, one row for each SRD background: its `id`, the three
/// `abilities` it may raise, its Origin `feat` (and `feat_list`), two `skills`, its `tool` (a tool
/// id, or `gaming_set`) and its `kit` (choice A).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackgroundFile {
    #[serde(rename = "content")]
    _content: String,
    #[serde(rename = "source")]
    _source: String,
    #[serde(rename = "revision")]
    _revision: u32,
    gold_choice_b_gp: u32,
    backgrounds: Vec<BackgroundRow>,
}

fn read_backgrounds(
    text: &str,
) -> Result<(Vec<(HeroBackground, SrdBackground)>, u32), HeroContentError> {
    let file: BackgroundFile = parse(HeroFile::Backgrounds, text)?;
    let mut rows: Vec<(HeroBackground, SrdBackground)> = Vec::new();
    for row in file.backgrounds {
        let id = row.id.clone();
        let background = HeroBackground::from_key(&id)
            .ok_or_else(|| unknown(HeroFile::Backgrounds, &id, "background", &id))?;
        if rows.iter().any(|(held, _)| *held == background) {
            return Err(HeroContentError::DuplicateRow {
                file: HeroFile::Backgrounds,
                row: id,
            });
        }
        let [first, second, third] = &row.abilities;
        let abilities = [
            ability(HeroFile::Backgrounds, &id, first)?,
            ability(HeroFile::Backgrounds, &id, second)?,
            ability(HeroFile::Backgrounds, &id, third)?,
        ];
        let [first, second] = &row.skills;
        let skills = [
            skill(HeroFile::Backgrounds, &id, first)?,
            skill(HeroFile::Backgrounds, &id, second)?,
        ];
        let feat = OriginFeat::from_key(&row.feat)
            .ok_or_else(|| unknown(HeroFile::Backgrounds, &id, "feat", &row.feat))?;
        if row.kit.armor.is_some() || row.kit.shield {
            return Err(HeroContentError::InvalidRow {
                file: HeroFile::Backgrounds,
                row: id,
                field: "kit",
            });
        }
        let tool = if row.tool == "gaming_set" {
            BackgroundTool::GamingSet
        } else {
            BackgroundTool::Fixed(tool(HeroFile::Backgrounds, &id, &row.tool)?)
        };
        rows.push((
            background,
            SrdBackground {
                abilities,
                feat,
                feat_list: row.feat_list.map(kept_text),
                skills,
                tool,
                kit: row.kit.into_kit(HeroFile::Backgrounds, &id)?,
            },
        ));
    }
    if rows.is_empty() {
        return Err(HeroContentError::MissingRow {
            file: HeroFile::Backgrounds,
            row: "any background".to_owned(),
        });
    }
    if file.gold_choice_b_gp > MOST_GOLD_GP
        || rows.iter().any(|(_, row)| row.kit.gold_gp > MOST_GOLD_GP)
    {
        return Err(HeroContentError::InvalidRow {
            file: HeroFile::Backgrounds,
            row: "gold".to_owned(),
            field: "gold_gp",
        });
    }
    Ok((rows, file.gold_choice_b_gp))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LineageFileRow {
    group: String,
    id: String,
    cantrips: Vec<String>,
    not_in_play: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpeciesRowFile {
    id: String,
    cantrips: Vec<String>,
    not_in_play: Vec<String>,
    lineages: Vec<LineageFileRow>,
}

/// `species.json`: `content`, `source` and `revision`, then `species`, one row for each SRD
/// species: its `id`, the `cantrips` every member knows, its `not_in_play` traits (worded as the
/// sheet shows them) and its `lineages`: each a `group`, `id`, `cantrips` and `not_in_play`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpeciesFile {
    #[serde(rename = "content")]
    _content: String,
    #[serde(rename = "source")]
    _source: String,
    #[serde(rename = "revision")]
    _revision: u32,
    species: Vec<SpeciesRowFile>,
}

fn read_species(text: &str, spells: &[SpellFacts]) -> Result<Vec<SpeciesRow>, HeroContentError> {
    let file: SpeciesFile = parse(HeroFile::Species, text)?;
    let mut rows: Vec<Option<SpeciesRow>> = HeroSpecies::ALL.iter().map(|_| None).collect();
    for row in file.species {
        let species = HeroSpecies::from_key(&row.id)
            .ok_or_else(|| unknown(HeroFile::Species, &row.id, "species", &row.id))?;
        if rows[species as usize].is_some() {
            return Err(HeroContentError::DuplicateRow {
                file: HeroFile::Species,
                row: row.id,
            });
        }
        let id = row.id.clone();
        let cantrips = |ids: &[String]| -> Result<&'static [&'static str], HeroContentError> {
            ids.iter()
                .map(|cantrip| {
                    let spell = spell_id(HeroFile::Species, &id, "cantrip", spells, cantrip)?;
                    let is_cantrip = spells
                        .iter()
                        .any(|held| held.id == spell && held.is_cantrip());
                    if is_cantrip {
                        Ok(spell)
                    } else {
                        Err(unknown(HeroFile::Species, &id, "cantrip", cantrip))
                    }
                })
                .collect::<Result<Vec<_>, _>>()
                .map(kept)
        };
        let mut lineages = Vec::new();
        for lineage in &row.lineages {
            let offered = crate::species::choice_groups(species).iter().any(|group| {
                group.id == lineage.group && group.options.contains(&lineage.id.as_str())
            });
            let repeated = lineages
                .iter()
                .any(|held: &LineageRow| held.group == lineage.group && held.id == lineage.id);
            if !offered {
                return Err(unknown(HeroFile::Species, &id, "lineage", &lineage.id));
            }
            if repeated {
                return Err(HeroContentError::DuplicateRow {
                    file: HeroFile::Species,
                    row: format!("{id}/{}", lineage.id),
                });
            }
            lineages.push(LineageRow {
                group: lineage.group.clone(),
                id: lineage.id.clone(),
                cantrips: cantrips(&lineage.cantrips)?,
                not_in_play: kept(lineage.not_in_play.iter().cloned().map(kept_text).collect()),
            });
        }
        // Every lineage or ancestry a species offers has its row: a missing one would silently
        // drop its grants.
        for group in crate::species::choice_groups(species) {
            if !matches!(
                group.id,
                "elven-lineage" | "gnomish-lineage" | "fiendish-legacy" | "giant-ancestry"
            ) {
                continue;
            }
            for option in group.options {
                if !lineages
                    .iter()
                    .any(|held| held.group == group.id && held.id == *option)
                {
                    return Err(HeroContentError::MissingRow {
                        file: HeroFile::Species,
                        row: format!("{id}/{option}"),
                    });
                }
            }
        }
        rows[species as usize] = Some(SpeciesRow {
            cantrips: cantrips(&row.cantrips)?,
            not_in_play: kept(row.not_in_play.into_iter().map(kept_text).collect()),
            lineages,
        });
    }
    rows.into_iter()
        .zip(HeroSpecies::ALL)
        .map(|(row, species)| {
            row.ok_or_else(|| HeroContentError::MissingRow {
                file: HeroFile::Species,
                row: species.key().to_owned(),
            })
        })
        .collect()
}
