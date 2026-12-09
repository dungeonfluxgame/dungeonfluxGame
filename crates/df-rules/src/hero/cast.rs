//! Whether a hero may cast a spell, and how: the checks before a slot is spent (Spells, SRD 5.2.1
//! pp. 103-106; Wizard, pp. 77-78).
//!
//! Owns `plan_cast`: the hero must cast spells in play and know the spell; a cantrip spends no
//! slot and is cast at level 0 (p. 104); a Ritual is a Ritual-tagged spell of the spellbook, cast
//! at its own level, 10 minutes longer and without a slot (Ritual Adept, p. 78; pp. 104, 187);
//! any other cast needs the spell prepared and a slot of the spell's level or higher that the
//! hero has (p. 104). Never does: spend the slot (the vitals do, and refuse a slot that is not
//! left) or say what the spell shows (the dungeon master narrates; Jev judges it).
use std::fmt;

use serde::{Deserialize, Serialize};

use super::sheet::{HeroSheet, SheetSpell, SpellSource, Spellcasting};
use crate::spells::{RITUAL_EXTRA_MINUTES, SpellFacts, spell};

/// A cast the rules allow: the spell, the slot level it spends (none for a cantrip or a Ritual)
/// and the minutes a Ritual adds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CastPlan {
    pub spell: &'static SpellFacts,
    /// The level the spell is cast at: 0 for a cantrip.
    pub level: u8,
    pub slot: Option<u8>,
    /// The limited feature whose use pays for the cast in place of a slot (`favored_enemy`).
    pub feature: Option<&'static str>,
    pub ritual: bool,
    pub extra_minutes: u16,
    /// The sheet's short key of the ability this cast uses: the granting source's own (a Magic
    /// Initiate feat's, an Invocation's, the class's).
    pub ability: &'static str,
    /// The casting time of the grant used (Pact of the Chain's Magic action, not the catalog's).
    pub casting_time: &'static str,
    /// What the grant restricts the cast to (Armor of Shadows: on yourself only).
    pub restriction: Option<&'static str>,
}

/// Why a cast is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cause", rename_all = "snake_case")]
pub enum CastError {
    /// The hero casts no spells in play.
    NotACaster,
    /// The catalog has no spell of the id.
    UnknownSpell { spell: String },
    /// The hero does not know the spell (not a cantrip of theirs, not in their spellbook).
    NotKnown { spell: String },
    /// A level 1+ spell cast with a slot must be prepared.
    NotPrepared { spell: String },
    /// Only a spell with the Ritual tag is cast as a Ritual.
    NotARitual { spell: String },
    /// The level does not suit the spell: a cantrip is cast at 0, a Ritual at the spell's own
    /// level, and a slot is never below the spell's level.
    InvalidLevel { spell: String, level: u8 },
    /// The hero has no spell slot of the level left (or none of that level at all).
    NoSlot { level: u8 },
}

impl CastError {
    pub fn key(&self) -> &'static str {
        match self {
            Self::NotACaster => "not_a_caster",
            Self::UnknownSpell { .. } => "unknown_spell",
            Self::NotKnown { .. } => "not_known",
            Self::NotPrepared { .. } => "not_prepared",
            Self::NotARitual { .. } => "not_a_ritual",
            Self::InvalidLevel { .. } => "invalid_level",
            Self::NoSlot { .. } => "no_slot",
        }
    }
}

impl fmt::Display for CastError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotACaster => formatter.write_str("the hero casts no spells"),
            Self::UnknownSpell { spell } => write!(formatter, "there is no spell {spell}"),
            Self::NotKnown { spell } => write!(formatter, "the hero does not know {spell}"),
            Self::NotPrepared { spell } => write!(formatter, "{spell} is not prepared"),
            Self::NotARitual { spell } => write!(formatter, "{spell} is not a ritual"),
            Self::InvalidLevel { spell, level } => {
                write!(formatter, "{spell} can't be cast at level {level}")
            }
            Self::NoSlot { level } => write!(formatter, "no level {level} spell slot is left"),
        }
    }
}

impl std::error::Error for CastError {}

/// The cast of `id` at `level` (as a Ritual when `as_ritual`) the rules allow `sheet`'s hero, or
/// why not; a spell with a limited feature's free use is cast with that use (`plan_cast_using`
/// with every use left).
pub fn plan_cast(
    sheet: &HeroSheet,
    id: &str,
    level: u8,
    as_ritual: bool,
) -> Result<CastPlan, CastError> {
    plan_cast_using(sheet, id, level, as_ritual, &|_| true)
}

/// `plan_cast` where `use_left` says whether a limited feature has a use left: a spell whose
/// `free_use` feature has one is cast with it and no slot; with none left it is cast with a slot
/// like any prepared spell. A granted spell (a lineage cantrip, a Magic Initiate spell, an
/// Invocation's spell) needs no class spellcasting; a hero who casts nothing has no spells at
/// all.
pub fn plan_cast_using(
    sheet: &HeroSheet,
    id: &str,
    level: u8,
    as_ritual: bool,
    use_left: &dyn Fn(&str) -> bool,
) -> Result<CastPlan, CastError> {
    plan_cast_from(sheet, id, level, as_ritual, None, use_left)
}

/// `plan_cast_using` for the grant named by `grant` only, when given (a `SheetSpell::grant_id`, or
/// just a source key): a cast button names the grant it shows, so another source's ability, free
/// use or restriction never answers for it. A Ritual needs a grant that may be cast as one: a
/// prepared grant that is not an at-will Invocation spell, or a spell of the Wizard's spellbook
/// (Ritual Adept, p. 78).
pub fn plan_cast_from(
    sheet: &HeroSheet,
    id: &str,
    level: u8,
    as_ritual: bool,
    grant: Option<&str>,
    use_left: &dyn Fn(&str) -> bool,
) -> Result<CastPlan, CastError> {
    let casting = sheet.spellcasting.as_ref().ok_or(CastError::NotACaster)?;
    let facts = spell(id).ok_or_else(|| CastError::UnknownSpell {
        spell: id.to_owned(),
    })?;
    let grants: Vec<&SheetSpell> = casting
        .grants(id)
        .filter(|known| {
            grant.is_none_or(|wanted| known.grant_id() == wanted || known.source.key() == wanted)
        })
        .collect();
    let first = grants.first().copied().ok_or_else(|| CastError::NotKnown {
        spell: id.to_owned(),
    })?;
    let invalid_level = || CastError::InvalidLevel {
        spell: id.to_owned(),
        level,
    };
    let plan =
        |grant: &SheetSpell, slot: Option<u8>, feature: Option<&'static str>, ritual: bool| {
            CastPlan {
                spell: facts,
                level,
                slot,
                feature,
                ritual,
                extra_minutes: if ritual { RITUAL_EXTRA_MINUTES } else { 0 },
                ability: grant.ability,
                casting_time: grant.casting_time,
                restriction: grant.restriction,
            }
        };
    if as_ritual {
        if !facts.ritual {
            return Err(CastError::NotARitual {
                spell: id.to_owned(),
            });
        }
        // A Ritual spends no slot, so it is cast only at the spell's own level (p. 187).
        if level != facts.level {
            return Err(invalid_level());
        }
        let eligible = grants.iter().find(|grant| {
            (grant.prepared && !grant.slotless)
                || (grant.source == SpellSource::Class && !grant.prepared)
        });
        let Some(grant) = eligible else {
            return Err(CastError::NotARitual {
                spell: id.to_owned(),
            });
        };
        return Ok(plan(grant, None, None, true));
    }
    if facts.is_cantrip() {
        if level != 0 {
            return Err(invalid_level());
        }
        return Ok(plan(first, None, None, false));
    }
    if level < facts.level {
        return Err(invalid_level());
    }
    // Several sources may grant one spell: the cast is paid by the first that can pay for it, in
    // the order of no slot (Invocation), a free use with one left, then a slot of a prepared grant.
    if let Some(grant) = grants.iter().find(|grant| grant.slotless) {
        if level != facts.level {
            return Err(invalid_level());
        }
        return Ok(plan(grant, None, None, false));
    }
    if level == facts.level
        && let Some((grant, feature)) = grants.iter().find_map(|grant| {
            grant
                .free_use
                .filter(|feature| use_left(feature))
                .map(|feature| (*grant, feature))
        })
    {
        return Ok(plan(grant, None, Some(feature), false));
    }
    let Some(grant) = grants.iter().find(|grant| grant.prepared) else {
        return Err(CastError::NotPrepared {
            spell: id.to_owned(),
        });
    };
    if !has_slot_level(casting, level) {
        return Err(CastError::NoSlot { level });
    }
    Ok(plan(grant, Some(level), None, false))
}

fn has_slot_level(casting: &Spellcasting, level: u8) -> bool {
    casting
        .slots
        .iter()
        .any(|slots| slots.level == level && slots.count > 0)
}
