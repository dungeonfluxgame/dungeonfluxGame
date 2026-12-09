//! The spells a level 1 spellcaster chooses from: the SRD 5.2.1 cantrips and level 1 spells of the
//! Bard, Cleric, Druid, Paladin, Ranger, Sorcerer, Warlock and Wizard lists (pp. 33-82), each with
//! its facts, the lists it is on and a short rules summary in our own words.
//!
//! Owns the catalog (`catalog`, read from the spell file the SRD manifest names), lookup by id
//! (`spell`), the spells of a class's list (`class_spells`), and the casting rules the catalog
//! needs: a Ritual takes 10 minutes longer and spends no slot (pp. 104, 187). Never does: list a
//! spell the SRD does not print, resolve a spell's effect (the dungeon master narrates it, Jev
//! judges what it reveals), or decide who may cast (`hero::plan_cast`).
use crate::hero::HeroClass;
use crate::listed::listed_enum;

/// The minutes a Ritual adds to a spell's casting time (SRD p. 104, "Rituals"; p. 187).
pub const RITUAL_EXTRA_MINUTES: u16 = 10;

listed_enum! {
    keyed
    /// The eight schools of magic (SRD p. 103).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SpellSchool {
        Abjuration,
        Conjuration,
        Divination,
        Enchantment,
        Evocation,
        Illusion,
        Necromancy,
        Transmutation,
    }
}

impl SpellSchool {
    pub fn key(self) -> &'static str {
        match self {
            Self::Abjuration => "abjuration",
            Self::Conjuration => "conjuration",
            Self::Divination => "divination",
            Self::Enchantment => "enchantment",
            Self::Evocation => "evocation",
            Self::Illusion => "illusion",
            Self::Necromancy => "necromancy",
            Self::Transmutation => "transmutation",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Abjuration => "Abjuration",
            Self::Conjuration => "Conjuration",
            Self::Divination => "Divination",
            Self::Enchantment => "Enchantment",
            Self::Evocation => "Evocation",
            Self::Illusion => "Illusion",
            Self::Necromancy => "Necromancy",
            Self::Transmutation => "Transmutation",
        }
    }
}

/// One spell's facts. `level` 0 is a cantrip. `casting_time` is the normal casting time; a spell
/// with `ritual` may also be cast as a Ritual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpellFacts {
    /// The kebab-case id a build picks and a cast names (`magic-missile`).
    pub id: &'static str,
    pub name: &'static str,
    pub level: u8,
    pub school: SpellSchool,
    pub ritual: bool,
    pub concentration: bool,
    pub casting_time: &'static str,
    pub range: &'static str,
    pub components: &'static str,
    pub duration: &'static str,
    /// What the spell does, in one or two plain sentences of our own.
    pub summary: &'static str,
    /// The printed SRD 5.2.1 page of the spell's description.
    pub page: u16,
    /// The class spell lists the spell is on.
    pub classes: &'static [HeroClass],
}

impl SpellFacts {
    pub fn is_cantrip(&self) -> bool {
        self.level == 0
    }
}

/// The spell whose id is `id`, if the catalog has it.
pub fn spell(id: &str) -> Option<&'static SpellFacts> {
    catalog().iter().find(|spell| spell.id == id)
}

/// The spells of `class`'s list of `level`, in list order; none for a class with no spell list.
pub fn class_spells(class: HeroClass, level: u8) -> impl Iterator<Item = &'static SpellFacts> {
    catalog()
        .iter()
        .filter(move |spell| spell.level == level && spell.classes.contains(&class))
}

/// Every Ritual spell of level 1 on any class's list, in list order (a Pact of the Tome Warlock
/// may take two, SRD p. 72).
pub fn level_one_rituals() -> impl Iterator<Item = &'static SpellFacts> {
    catalog()
        .iter()
        .filter(|spell| spell.level == 1 && spell.ritual)
}

/// Every cantrip on any class's list, in list order (a Pact of the Tome Warlock may take three,
/// SRD p. 72).
pub fn cantrips() -> impl Iterator<Item = &'static SpellFacts> {
    catalog().iter().filter(|spell| spell.level == 0)
}

/// Why a spell content file is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpellContentError {
    /// The text is not the content file's JSON shape.
    Unreadable { detail: String },
    /// A spell id is not lowercase kebab-case.
    InvalidId { id: String },
    /// Two spells have the same id.
    DuplicateId { id: String },
    /// A spell names a school the rules do not have.
    UnknownSchool { id: String, school: String },
    /// A spell is on the list of a class the rules do not have.
    UnknownClass { id: String, class: String },
    /// The file holds a level other than 0 or 1.
    UnsupportedLevel { id: String, level: u8 },
    /// A field that must say something is empty.
    EmptyField { id: String, field: &'static str },
    /// A cantrip is marked as a Ritual.
    RitualCantrip { id: String },
    /// The file holds no spell.
    Empty,
}

impl std::fmt::Display for SpellContentError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable { detail } => {
                write!(formatter, "the spell file is not readable: {detail}")
            }
            Self::InvalidId { id } => write!(formatter, "spell id \"{id}\" is not kebab-case"),
            Self::DuplicateId { id } => write!(formatter, "spell id \"{id}\" appears twice"),
            Self::UnknownSchool { id, school } => {
                write!(
                    formatter,
                    "spell {id} names the unknown school \"{school}\""
                )
            }
            Self::UnknownClass { id, class } => {
                write!(
                    formatter,
                    "spell {id} is on the unknown class list \"{class}\""
                )
            }
            Self::UnsupportedLevel { id, level } => write!(
                formatter,
                "spell {id} is level {level}; only cantrips and level 1 are held"
            ),
            Self::EmptyField { id, field } => write!(formatter, "spell {id} has an empty {field}"),
            Self::RitualCantrip { id } => write!(formatter, "cantrip {id} is marked as a Ritual"),
            Self::Empty => formatter.write_str("the spell file holds no spell"),
        }
    }
}

impl std::error::Error for SpellContentError {}

/// The file's shape. `content`, `source` and `revision` pin what the file is; they are required
/// and not read by the rules.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SpellFile {
    #[serde(rename = "content")]
    _content: String,
    #[serde(rename = "source")]
    _source: String,
    #[serde(rename = "revision")]
    _revision: u32,
    spells: Vec<SpellRow>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SpellRow {
    id: String,
    name: String,
    level: u8,
    school: String,
    ritual: bool,
    concentration: bool,
    casting_time: String,
    range: String,
    components: String,
    duration: String,
    summary: String,
    page: u16,
    classes: Vec<String>,
}

fn kept(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

impl SpellRow {
    fn check(&self) -> Result<(), SpellContentError> {
        let id = &self.id;
        if id.is_empty()
            || !id
                .chars()
                .all(|character| character.is_ascii_lowercase() || character == '-')
        {
            return Err(SpellContentError::InvalidId { id: id.clone() });
        }
        if self.level > 1 {
            return Err(SpellContentError::UnsupportedLevel {
                id: id.clone(),
                level: self.level,
            });
        }
        if self.level == 0 && self.ritual {
            return Err(SpellContentError::RitualCantrip { id: id.clone() });
        }
        for (field, text) in [
            ("name", &self.name),
            ("casting_time", &self.casting_time),
            ("range", &self.range),
            ("duration", &self.duration),
            ("summary", &self.summary),
        ] {
            if text.trim().is_empty() {
                return Err(SpellContentError::EmptyField {
                    id: id.clone(),
                    field,
                });
            }
        }
        Ok(())
    }

    fn into_facts(self) -> Result<SpellFacts, SpellContentError> {
        let school = SpellSchool::from_key(&self.school).ok_or_else(|| {
            SpellContentError::UnknownSchool {
                id: self.id.clone(),
                school: self.school.clone(),
            }
        })?;
        let classes = self
            .classes
            .iter()
            .map(|key| {
                HeroClass::from_key(key).ok_or_else(|| SpellContentError::UnknownClass {
                    id: self.id.clone(),
                    class: key.clone(),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(SpellFacts {
            id: kept(self.id),
            name: kept(self.name),
            level: self.level,
            school,
            ritual: self.ritual,
            concentration: self.concentration,
            casting_time: kept(self.casting_time),
            range: kept(self.range),
            components: kept(self.components),
            duration: kept(self.duration),
            summary: kept(self.summary),
            page: self.page,
            classes: Box::leak(classes.into_boxed_slice()),
        })
    }
}

/// Reads a spell content file into the catalog's rows, in the file's order, refusing it whole when
/// any row is malformed. The rows' text lives for the rest of the process, as the catalog's does.
pub fn read_spell_content(json: &str) -> Result<Vec<SpellFacts>, SpellContentError> {
    let file: SpellFile =
        serde_json::from_str(json).map_err(|error| SpellContentError::Unreadable {
            detail: error.to_string(),
        })?;
    if file.spells.is_empty() {
        return Err(SpellContentError::Empty);
    }
    let mut seen: Vec<&str> = Vec::new();
    for row in &file.spells {
        row.check()?;
        if seen.contains(&row.id.as_str()) {
            return Err(SpellContentError::DuplicateId { id: row.id.clone() });
        }
        seen.push(&row.id);
    }
    file.spells.into_iter().map(SpellRow::into_facts).collect()
}

/// The catalog: the installed ruleset's spells (`srd::ruleset`), read from the spell content file
/// the manifest names.
pub fn catalog() -> &'static [SpellFacts] {
    crate::srd::ruleset().spells()
}

#[cfg(test)]
mod tests {
    use super::HeroClass::{Bard, Cleric, Druid, Paladin, Ranger, Sorcerer, Warlock, Wizard};
    use super::*;

    fn one(edit: impl Fn(&mut serde_json::Value)) -> String {
        let mut file: serde_json::Value =
            serde_json::from_str(crate::srd::fixture::SPELLS).unwrap();
        edit(&mut file["spells"][0]);
        file.to_string()
    }

    #[test]
    fn a_malformed_content_file_is_refused_with_its_reason() {
        assert!(read_spell_content(crate::srd::fixture::SPELLS).is_ok());
        assert!(matches!(
            read_spell_content("{}"),
            Err(SpellContentError::Unreadable { .. })
        ));
        assert_eq!(
            read_spell_content(r#"{"content":"x","source":"y","revision":1,"spells":[]}"#),
            Err(SpellContentError::Empty)
        );
        let id = |value: &'static str| one(move |row| row["id"] = value.into());
        assert!(matches!(
            read_spell_content(&id("Bad Id")),
            Err(SpellContentError::InvalidId { .. })
        ));
        assert!(matches!(
            read_spell_content(&one(|row| row["school"] = "sorcery".into())),
            Err(SpellContentError::UnknownSchool { .. })
        ));
        assert!(matches!(
            read_spell_content(&one(|row| row["classes"] = serde_json::json!(["jester"]))),
            Err(SpellContentError::UnknownClass { .. })
        ));
        assert!(matches!(
            read_spell_content(&one(|row| row["level"] = 4.into())),
            Err(SpellContentError::UnsupportedLevel { .. })
        ));
        assert!(matches!(
            read_spell_content(&one(|row| row["summary"] = "".into())),
            Err(SpellContentError::EmptyField { .. })
        ));
        assert!(matches!(
            read_spell_content(&one(|row| row["ritual"] = true.into())),
            Err(SpellContentError::RitualCantrip { .. })
        ));
        let mut file: serde_json::Value =
            serde_json::from_str(crate::srd::fixture::SPELLS).unwrap();
        let first = file["spells"][0].clone();
        file["spells"].as_array_mut().unwrap().push(first);
        assert!(matches!(
            read_spell_content(&file.to_string()),
            Err(SpellContentError::DuplicateId { .. })
        ));
        assert!(matches!(
            read_spell_content(&one(|row| row["surprise"] = 1.into())),
            Err(SpellContentError::Unreadable { .. })
        ));
    }

    #[test]
    fn the_catalog_holds_each_class_list_of_the_srd_class_chapters() {
        let counts = |class| {
            (
                class_spells(class, 0).count(),
                class_spells(class, 1).count(),
            )
        };
        assert_eq!(counts(Wizard), (15, 30));
        assert_eq!(counts(Bard), (10, 23));
        assert_eq!(counts(Cleric), (7, 15));
        assert_eq!(counts(Druid), (11, 18));
        assert_eq!(counts(Paladin), (0, 13));
        assert_eq!(counts(Ranger), (0, 13));
        assert_eq!(counts(Sorcerer), (16, 21));
        assert_eq!(counts(Warlock), (7, 12));
        let rituals: Vec<_> = level_one_rituals().map(|spell| spell.id).collect();
        assert_eq!(
            rituals,
            [
                "alarm",
                "comprehend-languages",
                "detect-magic",
                "detect-poison-and-disease",
                "find-familiar",
                "floating-disk",
                "identify",
                "illusory-script",
                "purify-food-and-drink",
                "speak-with-animals",
                "unseen-servant",
            ]
        );
        for id in [
            "light",
            "mage-hand",
            "prestidigitation",
            "detect-magic",
            "comprehend-languages",
            "identify",
        ] {
            assert!(spell(id).is_some(), "{id}");
        }
    }

    #[test]
    fn ids_are_unique_and_kebab_case() {
        for (index, spell) in catalog().iter().enumerate() {
            assert!(
                spell
                    .id
                    .chars()
                    .all(|character| character.is_ascii_lowercase() || character == '-'),
                "{}",
                spell.id
            );
            assert!(
                catalog()[..index]
                    .iter()
                    .all(|earlier| earlier.id != spell.id)
            );
        }
    }

    #[test]
    fn school_keys_read_back() {
        for school in SpellSchool::ALL {
            assert_eq!(SpellSchool::from_key(school.key()), Some(*school));
        }
    }
}
