//! Narrative spellcasting, class healing features, potions, damage, and rests (`ALPHA-158`).
//!
//! Owns two surfaces ready for the Storyteller turn loop:
//! 1. Live hero magic & vitals snapshots ([`collect_hero_magic_snapshot`],
//!    [`collect_hero_magic_facts`]) derived from `creation.json` and `hero-states.json` so the
//!    Storyteller always sees real HP, spell slots, cantrips, prepared spells, and class pools.
//! 2. Closed-schema mechanical execution ([`NarrativeMagicAction`],
//!    [`narrative_magic_action_schema`], [`execute_narrative_magic_action`],
//!    [`resolve_phone_cast_healing`]) that validates and spends slots through
//!    [`super::cast::cast_spell_from`], rolls real SRD 5.2.1 healing dice through
//!    [`crate::persona::check::CheckRoutes::resolve_narrative_healing_roll`], mutates vitals only
//!    through [`super::vitals::apply_vitals`], and pushes live party/phone refreshes.
//!
//! Never does: keyword or word-list matching on player prose, fabricate success when rules
//! refuse, or bypass `df-rules` validation. Every execution emits one `NARRATIVE magic_applied`
//! or `NARRATIVE magic_refused` audit line free of freeform player prose.

mod healing;
mod snapshot;
mod vitals_ops;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use self::healing::resolve_phone_cast_healing;
pub use self::snapshot::{
    collect_hero_magic_facts, collect_hero_magic_snapshot, parse_spell_duration_minutes,
    timed_spell_duration_minutes,
};

use self::healing::{
    execute_cast_spell, execute_healing_potion, execute_lay_on_hands, execute_second_wind,
};
use self::vitals_ops::{
    execute_apply_damage, execute_rest, record_outcome_line, refresh_live_vitals,
};
use crate::state::AppState;

/// Canonical SRD 5.2.1 feature key for Paladin's Lay on Hands (SRD 5.2.1 p. 61).
pub const LAY_ON_HANDS: &str = "lay_on_hands";

/// Remaining and maximum spell slots of one spell level for a hero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroSpellSlotSnapshot {
    pub level: u8,
    pub left: u8,
    pub maximum: u8,
}

/// Remaining and maximum uses (or HP pool points) of one limited class feature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroFeatureSnapshot {
    pub feature: String,
    pub left: u16,
    pub maximum: u16,
}

/// One prepared level 1+ spell carried by a hero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroPreparedSpellSnapshot {
    pub id: String,
    pub name: String,
    pub level: u8,
    pub ritual: bool,
    pub concentration: bool,
}

/// Compact live magic & vitals snapshot of one built hero for Storyteller turn facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroMagicSnapshot {
    pub current_hp: u32,
    pub max_hp: u32,
    pub temp_hp: u32,
    pub hit_dice_left: u8,
    pub hit_dice_max: u8,
    pub spell_slots: Vec<HeroSpellSlotSnapshot>,
    pub features: Vec<HeroFeatureSnapshot>,
    pub spellcasting_ability: Option<String>,
    pub spellcasting_mod: Option<i8>,
    pub spell_save_dc: Option<u8>,
    pub spell_attack_bonus: Option<i8>,
    pub cantrips: Vec<String>,
    pub prepared_spells: Vec<HeroPreparedSpellSnapshot>,
}

/// Closed-schema mechanical action the Storyteller may emit to resolve spellcasting, healing,
/// damage, or rests in narrative play.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NarrativeMagicAction {
    CastSpell {
        caster_seat: u64,
        #[serde(default)]
        target_seat: Option<u64>,
        spell_id: String,
        slot_level: u8,
        #[serde(default)]
        as_ritual: bool,
        #[serde(default)]
        healing_dice: Option<String>,
    },
    UseLayOnHands {
        caster_seat: u64,
        target_seat: u64,
        amount: u16,
    },
    UseSecondWind {
        seat: u64,
    },
    UseHealingPotion {
        actor_seat: u64,
        target_seat: u64,
    },
    ApplyDamage {
        target_seat: u64,
        amount: u16,
        reason: String,
    },
    ShortRest {
        seats: Vec<u64>,
    },
    LongRest {
        seats: Vec<u64>,
    },
}

impl NarrativeMagicAction {
    /// Stable closed snake_case key naming this action kind for audit lines.
    #[must_use]
    pub fn kind_key(&self) -> &'static str {
        match self {
            Self::CastSpell { .. } => "cast_spell",
            Self::UseLayOnHands { .. } => "use_lay_on_hands",
            Self::UseSecondWind { .. } => "use_second_wind",
            Self::UseHealingPotion { .. } => "use_healing_potion",
            Self::ApplyDamage { .. } => "apply_damage",
            Self::ShortRest { .. } => "short_rest",
            Self::LongRest { .. } => "long_rest",
        }
    }
}

/// Structured result of executing a [`NarrativeMagicAction`] or phone-cast healing roll.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NarrativeMagicOutcome {
    pub applied: bool,
    pub summary: String,
    pub caster_seat: Option<u64>,
    pub target_seat: Option<u64>,
    pub hp_before: Option<u16>,
    pub hp_after: Option<u16>,
    pub max_hp: Option<u16>,
    pub slot_spent: Option<u8>,
    pub healed_amount: Option<u16>,
    pub roll_total: Option<i32>,
    pub refused_reason: Option<String>,
}

/// Strict JSON Schema for [`NarrativeMagicAction`] compatible with structured-output models.
#[must_use]
pub fn narrative_magic_action_schema() -> Value {
    let seat_int = json!({ "type": "integer", "minimum": 1 });
    let nullable_seat = json!({ "anyOf": [{ "type": "null" }, seat_int] });
    json!({
        "anyOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "kind", "caster_seat", "target_seat", "spell_id",
                    "slot_level", "as_ritual", "healing_dice"
                ],
                "properties": {
                    "kind": { "type": "string", "enum": ["cast_spell"] },
                    "caster_seat": seat_int,
                    "target_seat": nullable_seat,
                    "spell_id": { "type": "string", "minLength": 1 },
                    "slot_level": { "type": "integer", "minimum": 0, "maximum": 9 },
                    "as_ritual": { "type": "boolean" },
                    "healing_dice": {
                        "anyOf": [{ "type": "null" }, { "type": "string", "minLength": 2 }]
                    }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "caster_seat", "target_seat", "amount"],
                "properties": {
                    "kind": { "type": "string", "enum": ["use_lay_on_hands"] },
                    "caster_seat": seat_int,
                    "target_seat": seat_int,
                    "amount": { "type": "integer", "minimum": 1 }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "seat"],
                "properties": {
                    "kind": { "type": "string", "enum": ["use_second_wind"] },
                    "seat": seat_int
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "actor_seat", "target_seat"],
                "properties": {
                    "kind": { "type": "string", "enum": ["use_healing_potion"] },
                    "actor_seat": seat_int,
                    "target_seat": seat_int
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "target_seat", "amount", "reason"],
                "properties": {
                    "kind": { "type": "string", "enum": ["apply_damage"] },
                    "target_seat": seat_int,
                    "amount": { "type": "integer", "minimum": 1 },
                    "reason": { "type": "string", "minLength": 1 }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "seats"],
                "properties": {
                    "kind": { "type": "string", "enum": ["short_rest"] },
                    "seats": { "type": "array", "minItems": 1, "items": seat_int }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "seats"],
                "properties": {
                    "kind": { "type": "string", "enum": ["long_rest"] },
                    "seats": { "type": "array", "minItems": 1, "items": seat_int }
                }
            }
        ]
    })
}

/// Executes one validated [`NarrativeMagicAction`] against live host vitals, spell slots,
/// inventory, and the TV dice roller, emitting an audit line and refreshing live party views.
pub async fn execute_narrative_magic_action(
    app: &AppState,
    action: &NarrativeMagicAction,
) -> NarrativeMagicOutcome {
    let outcome = match action {
        NarrativeMagicAction::CastSpell {
            caster_seat,
            target_seat,
            spell_id,
            slot_level,
            as_ritual,
            healing_dice,
        } => {
            execute_cast_spell(
                app,
                *caster_seat,
                *target_seat,
                spell_id,
                *slot_level,
                *as_ritual,
                healing_dice.as_deref(),
            )
            .await
        }
        NarrativeMagicAction::UseLayOnHands {
            caster_seat,
            target_seat,
            amount,
        } => execute_lay_on_hands(app, *caster_seat, *target_seat, *amount).await,
        NarrativeMagicAction::UseSecondWind { seat } => execute_second_wind(app, *seat).await,
        NarrativeMagicAction::UseHealingPotion {
            actor_seat,
            target_seat,
        } => execute_healing_potion(app, *actor_seat, *target_seat).await,
        NarrativeMagicAction::ApplyDamage {
            target_seat,
            amount,
            reason,
        } => execute_apply_damage(app, *target_seat, *amount, reason).await,
        NarrativeMagicAction::ShortRest { seats } => execute_rest(app, seats, false).await,
        NarrativeMagicAction::LongRest { seats } => execute_rest(app, seats, true).await,
    };
    record_outcome_line(app, action.kind_key(), &outcome);
    if outcome.applied {
        refresh_live_vitals(app).await;
    }
    outcome
}
