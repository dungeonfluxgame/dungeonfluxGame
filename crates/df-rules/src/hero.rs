//! A hero of any SRD 5.2.1 build: the offers, the derived level 1 sheet and "Surprise me"
//! (`planning/phone-and-creation.md` P2; rules coverage R01 and R03).
//!
//! The selected source is SRD 5.2.1 (`development/rules-sources/srd-5.2.1-en.pdf`): its nine
//! species, twelve classes and four backgrounds are offered with their creation facts, and every
//! class is playable at level 1 with its features, skills, training, equipment choices and, for a
//! caster, its cantrips and level 1 spells. A core option the SRD does not print (the Aasimar,
//! twelve backgrounds) is not offered, and a pick of one is refused. A build is never played as
//! another one: what the rules cannot play yet (species traits without a handler, casting beyond
//! the sheet) is a `DesignMark` on the sheet.
//!
//! Reading order: `catalog` (the facts), `choices` (the offers and what a build asks for),
//! `derive` (the checks and the typed build), `numbers` (the sheet's numbers), `class_features`
//! (every class's level 1 features, spellcasting and training), `sheet` (its shape), `surprise`
//! (a full legal build from a species and class), `vitals` (the live Hit
//! Points, uses and spell slots) and `cast` (whether a spell may be cast). Pure: no I/O, no clock,
//! no dice; "Surprise me" takes the caller's choice of index.
mod bounds;
mod cast;
mod catalog;
mod choices;
mod class_features;
mod content;
mod derive;
mod numbers;
mod sheet;
mod surprise;
mod vitals;

pub use bounds::{
    HeroPhysicalBounds, armor_proficiency_allows, costly_material_cp, required_ammunition,
};
pub use cast::{CastError, CastPlan, plan_cast, plan_cast_from, plan_cast_using};
pub(crate) use catalog::SPELLBOOK_SPELLS;
pub use catalog::{CoreSpecies, HeroBackground, HeroClass, Tool};
pub use choices::{
    DesignOnlyReason, FightingStyle, HeroOffer, HeroOffers, OfferStatus, POINT_BUY_BUDGET,
    POINT_COSTS, because, build_groups, hero_offers, option_detail, option_id,
};
pub(crate) use content::HeroContent;
pub(crate) use content::LineageRow;
pub use content::{HeroContentError, HeroFile};
pub use derive::{derive_hero, starting_kit};
pub use numbers::{HERO_RULES_SOURCE, HERO_SHEET_SCHEMA, LEVEL_ONE_PROFICIENCY_BONUS};
pub use sheet::{
    AbilityTable, DesignMark, Explained, FeatureStatus, HeroSheet, HitPoints, SheetAttack,
    SheetHealing, SheetMastery, SheetSpell, SheetUse, SlotCount, SpellSource, Spellcasting,
    StartingItem, StartingKit, short_key,
};
pub use surprise::{Pick, check_choice, check_slot, fill_build, surprise_build};
pub use vitals::{
    ARCANE_RECOVERY, Condition, FeatureUses, HeroVitals, LONG_REST_COOLDOWN_SECS, MAX_EXHAUSTION,
    SECOND_WIND, SpellSlots, VitalsChange, VitalsError,
};

/// The choice slots a build fills, for callers that name one.
pub mod slots {
    pub use super::choices::{
        ABILITY_INCREASE, ABILITY_METHOD, ALIGNMENT, BACKGROUND, BACKGROUND_EQUIPMENT, CANTRIPS,
        CLASS, CLASS_EQUIPMENT, CLASS_SKILLS, DIVINE_ORDER, EXPERTISE, FIGHTING_STYLE, GAMING_SET,
        INCREASE_ONE, INCREASE_TWO, INSTRUMENTS, INVOCATION, LANGUAGES, MONK_TOOL, ONE_EACH,
        POINT_BUY, PREPARED, PRIMAL_ORDER, ROGUE_LANGUAGE, SKILLED, SPECIES, SPECIES_SPELLCASTING,
        SPELLBOOK, STANDARD_ARRAY, TOME_CANTRIPS, TOME_RITUALS, TWO_AND_ONE, VERSATILE,
        VERSATILE_SPELL_LIST, WEAPON_MASTERY,
    };
}

#[cfg(test)]
mod class_features_tests;
#[cfg(test)]
mod hero_tests;
#[cfg(test)]
mod origin_tests;
