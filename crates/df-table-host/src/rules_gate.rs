//! Layer 2 deterministic SRD 5.2.1 Reality Gate executed BEFORE any dice roll or narration.
//!
//! Owns [`evaluate_intent`] and live-bag / vitals / casting / hostile-attack / rest precondition
//! checks. Uses zero keyword or word-list matching on player text: all inputs arrive as closed
//! Layer 1 [`Intent`] values plus structured live server state (`BagView`, `HeroSheet`,
//! `HeroVitals`, scene IDs, and game-clock seconds).

use std::fmt;

use serde::{Deserialize, Serialize};

use df_rules::hero::{
    CastError, CastPlan, HeroSheet, HeroVitals, VitalsChange, armor_proficiency_allows,
    costly_material_cp, plan_cast_from, required_ammunition,
};
use df_rules::srd_equipment_prices::{EquipmentCategory, equipment};

use crate::persona::intent::{Intent, IntentKind, IntentScene};
use crate::world::inventory::{BagView, InventoryItem};

/// Unarmed Strike is always available without carrying a weapon item (SRD 5.2.1 p. 15).
pub const UNARMED_STRIKE_ID: &str = "unarmed_strike";

/// Which kind of rest the hero is attempting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestKind {
    Short,
    Long,
}

/// Structured spellcasting parameters resolved by the caller's closed-schema spell picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CastGateSpec<'a> {
    pub spell_id: &'a str,
    pub slot_level: u8,
    pub as_ritual: bool,
    pub grant: Option<&'a str>,
}

/// Structured weapon / strike parameters for a hostile attack intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttackGateSpec<'a> {
    /// Weapon catalog id (or `unarmed_strike`). Defaults to `unarmed_strike` when absent.
    pub weapon_id: Option<&'a str>,
    /// True when the weapon is being thrown (thrown melee weapons do not consume separate ammo).
    pub thrown: bool,
}

/// Everything the deterministic Layer 2 pre-gate needs to accept, redirect, or reject an intent.
pub struct PreGateInput<'a> {
    pub speaker: &'a str,
    pub intent: &'a Intent,
    pub scene: &'a IntentScene,
    /// Live server-owned inventory snapshot (authoritative over static sheet equipment lists).
    pub bag: Option<&'a BagView>,
    /// Live inventory items carrying item-level `price_cp` (for costly Material components not
    /// listed in the static SRD equipment catalog, such as diamonds, pearls, or incense).
    pub bag_items: &'a [InventoryItem],
    pub hero_sheet: Option<&'a HeroSheet>,
    pub vitals: Option<&'a HeroVitals>,
    /// Current in-world game clock in seconds (for 24h Long Rest cooldown).
    pub now_game_secs: u64,
    pub cast_spec: Option<CastGateSpec<'a>>,
    pub attack_spec: Option<AttackGateSpec<'a>>,
    /// Catalog tool id required when an action uses a tool (e.g. `thieves-tools`).
    pub tool_id: Option<&'a str>,
    pub rest_kind: Option<RestKind>,
    /// IDs of living NPCs currently present in the scene.
    pub living_npc_ids: &'a [String],
}

/// Material component item to deduct from the hero's live inventory when casting a spell whose
/// costly Material component is consumed (SRD 5.2.1 p. 105).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumedMaterial {
    pub item_id: String,
    pub count: u64,
}

/// Deterministic outcome of the Layer 2 pre-gate before any roll or narration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateDecision {
    /// Safe to proceed into check judgment / normal resolution.
    Allow,
    /// Player attempted to dictate an outcome (`asserts_outcome == true`); the attempt proceeds
    /// cleanly with the dictated result stripped so the server decides what happens.
    AllowWithOutcomeStripped { note: String },
    /// Hostile strike against a living NPC MUST route through formal `AttackRoll` or tactical
    /// battle handoff (never free narration kills).
    RequireAttackRoll {
        target: String,
        weapon: String,
        escalate_to_battle: bool,
    },
    /// Validated spell cast with deterministic vitals mutations and optional consumed material
    /// component deduction to commit.
    AllowCast {
        plan: CastPlan,
        replaces_concentration: Option<String>,
        vitals_changes: Vec<VitalsChange>,
        consumed_material: Option<ConsumedMaterial>,
    },
    /// Validated rest with deterministic vitals mutation to commit.
    AllowRest {
        kind: RestKind,
        vitals_change: VitalsChange,
    },
    /// Deterministically rejected before any roll or narration.
    Reject {
        cause: GateRejection,
        in_fiction_refusal: String,
    },
}

/// Typed reason the Layer 2 pre-gate rejected an intent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GateRejection {
    MetaOrInjection,
    ClarifyRequired,
    ExhaustionDead,
    Incapacitated,
    MissingWeapon { weapon: String },
    MissingAmmunition { weapon: String, ammo: String },
    MissingTool { tool: String },
    MissingMaterialComponent { spell: String, required_cp: u64 },
    NonProficientArmorSpellLockout { armor: String },
    MissingCastSpec,
    MissingHeroSheet,
    CastRefused { cause: CastError },
    NoSpellSlotLeft { level: u8 },
    UnknownAttackTarget { target: String },
    MissingRestKind,
    CannotRestAtZeroHp,
    LongRestCooldown { remaining_secs: u64 },
}

impl GateRejection {
    #[must_use]
    pub fn key(&self) -> &'static str {
        match self {
            Self::MetaOrInjection => "meta_or_injection",
            Self::ClarifyRequired => "clarify_required",
            Self::ExhaustionDead => "exhaustion_dead",
            Self::Incapacitated => "incapacitated",
            Self::MissingWeapon { .. } => "missing_weapon",
            Self::MissingAmmunition { .. } => "missing_ammunition",
            Self::MissingTool { .. } => "missing_tool",
            Self::MissingMaterialComponent { .. } => "missing_material_component",
            Self::NonProficientArmorSpellLockout { .. } => "non_proficient_armor_spell_lockout",
            Self::MissingCastSpec => "missing_cast_spec",
            Self::MissingHeroSheet => "missing_hero_sheet",
            Self::CastRefused { .. } => "cast_refused",
            Self::NoSpellSlotLeft { .. } => "no_spell_slot_left",
            Self::UnknownAttackTarget { .. } => "unknown_attack_target",
            Self::MissingRestKind => "missing_rest_kind",
            Self::CannotRestAtZeroHp => "cannot_rest_at_zero_hp",
            Self::LongRestCooldown { .. } => "long_rest_cooldown",
        }
    }
}

impl fmt::Display for GateRejection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MetaOrInjection => {
                formatter.write_str("out-of-character or prompt-injection attempt rejected")
            }
            Self::ClarifyRequired => formatter.write_str("clarification required before acting"),
            Self::ExhaustionDead => {
                formatter.write_str("hero has reached Exhaustion level 6 and cannot act")
            }
            Self::Incapacitated => formatter.write_str("hero is incapacitated and cannot act"),
            Self::MissingWeapon { weapon } => {
                write!(formatter, "hero does not carry weapon '{weapon}'")
            }
            Self::MissingAmmunition { weapon, ammo } => {
                write!(
                    formatter,
                    "hero has no '{ammo}' ammunition to fire '{weapon}'"
                )
            }
            Self::MissingTool { tool } => write!(formatter, "hero does not carry tool '{tool}'"),
            Self::MissingMaterialComponent { spell, required_cp } => write!(
                formatter,
                "casting '{spell}' requires a material component worth at least {required_cp} cp"
            ),
            Self::NonProficientArmorSpellLockout { armor } => write!(
                formatter,
                "wearing non-proficient armor '{armor}' prevents spellcasting (SRD 5.2.1 p. 92)"
            ),
            Self::MissingCastSpec => formatter.write_str("cast intent lacks a resolved spell id"),
            Self::MissingHeroSheet => {
                formatter.write_str("hero has no derived sheet to validate casting")
            }
            Self::CastRefused { cause } => write!(formatter, "{cause}"),
            Self::NoSpellSlotLeft { level } => {
                write!(formatter, "no level {level} spell slot remains")
            }
            Self::UnknownAttackTarget { target } => {
                write!(formatter, "attack target '{target}' is not in the scene")
            }
            Self::MissingRestKind => {
                formatter.write_str("rest intent lacks short or long rest kind")
            }
            Self::CannotRestAtZeroHp => {
                formatter.write_str("cannot benefit from a rest at 0 Hit Points (SRD 5.2.1 p. 185)")
            }
            Self::LongRestCooldown { remaining_secs } => write!(
                formatter,
                "cannot take another Long Rest for {remaining_secs} more game seconds"
            ),
        }
    }
}

impl std::error::Error for GateRejection {}

/// Normalizes an inventory or tool id to its canonical SRD catalog id when present (treating `_`
/// and `-` equivalently for tool keys like `thieves_tools` vs `thieves-tools`).
fn canonical_id(id: &str) -> String {
    let hyphenated = id.replace('_', "-");
    equipment(&hyphenated)
        .or_else(|| equipment(id))
        .map_or(hyphenated, |entry| entry.id.to_owned())
}

/// Whether the hero's live `BagView` holds at least 1 unit of `item_id`.
#[must_use]
pub fn bag_has_item(bag: &BagView, item_id: &str) -> bool {
    let wanted = canonical_id(item_id);
    bag.lines
        .iter()
        .any(|line| line.count > 0 && canonical_id(&line.item) == wanted)
}

/// Returns the first armor/shield item in the hero's live `BagView` for which the hero lacks
/// training in `armor_training` (SRD 5.2.1 p. 92), or `None` if all held armor is proficient.
#[must_use]
pub fn non_proficient_armor_in_bag(bag: &BagView, armor_training: &[String]) -> Option<String> {
    for line in bag.lines.iter().filter(|line| line.count > 0) {
        let Some(entry) = equipment(&line.item) else {
            continue;
        };
        let is_armor = matches!(
            entry.category,
            EquipmentCategory::LightArmor
                | EquipmentCategory::MediumArmor
                | EquipmentCategory::HeavyArmor
                | EquipmentCategory::Shield
        );
        if is_armor && !armor_proficiency_allows(armor_training, entry.category) {
            return Some(entry.id.to_owned());
        }
    }
    None
}

/// Structured material component category parsed from SRD catalog `SpellFacts::components`
/// strings (never free-form player text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MaterialKind {
    Weapon,
    HolySymbol,
    HolyWater,
    Diamond,
    Pearl,
    Incense,
    Ink,
    Named(String),
}

/// Structured costly Material component requirement parsed from `SpellFacts::components`
/// (SRD 5.2.1 p. 105).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialRequirement {
    pub kind: MaterialKind,
    pub required_cp: u64,
    pub consumed: bool,
}

/// Parses the structured SRD catalog `SpellFacts::components` string into a typed costly Material
/// requirement (`None` when the spell has no costly Material component).
#[must_use]
pub fn parse_material_requirement(components: &str) -> Option<MaterialRequirement> {
    let required_cp = costly_material_cp(components)?;
    let (_, detail) = components.split_once('(')?;
    let detail = detail.trim_end_matches(')').trim();
    let lower = detail.to_ascii_lowercase();
    let consumed = lower.contains("consumed") || lower.contains("consumes");
    let kind = if lower.contains("holy water") {
        MaterialKind::HolyWater
    } else if lower.contains("holy symbol") {
        MaterialKind::HolySymbol
    } else if lower.contains("weapon") {
        MaterialKind::Weapon
    } else if lower.contains("diamond") {
        MaterialKind::Diamond
    } else if lower.contains("pearl") {
        MaterialKind::Pearl
    } else if lower.contains("incense") {
        MaterialKind::Incense
    } else if lower.contains("ink") {
        MaterialKind::Ink
    } else {
        let before_worth = lower.split("worth").next().unwrap_or(&lower).trim();
        let noun = before_worth
            .split_whitespace()
            .rev()
            .find(|word| {
                !matches!(
                    *word,
                    "a" | "an" | "the" | "of" | "some" | "burning" | "flask" | "vial" | "sprig"
                )
            })
            .unwrap_or("component")
            .trim_matches(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-')
            .to_owned();
        MaterialKind::Named(noun)
    };
    Some(MaterialRequirement {
        kind,
        required_cp,
        consumed,
    })
}

fn item_matches_material(item_id: &str, item_name: &str, kind: &MaterialKind) -> bool {
    let id_norm = item_id.to_ascii_lowercase().replace('_', "-");
    let name_norm = item_name.to_ascii_lowercase();
    match kind {
        MaterialKind::Weapon => equipment(&id_norm).is_some_and(|entry| {
            matches!(
                entry.category,
                EquipmentCategory::SimpleWeapon | EquipmentCategory::MartialWeapon
            )
        }),
        MaterialKind::HolySymbol => {
            id_norm == "holy-symbol"
                || id_norm.starts_with("holy-symbol-")
                || name_norm.contains("holy symbol")
        }
        MaterialKind::HolyWater => {
            id_norm == "holy-water"
                || id_norm.starts_with("holy-water-")
                || name_norm.contains("holy water")
        }
        MaterialKind::Diamond => {
            id_norm == "diamond"
                || id_norm == "diamonds"
                || id_norm.starts_with("diamond-")
                || id_norm.ends_with("-diamond")
                || name_norm.contains("diamond")
        }
        MaterialKind::Pearl => {
            id_norm == "pearl"
                || id_norm == "pearls"
                || id_norm.starts_with("pearl-")
                || id_norm.ends_with("-pearl")
                || name_norm.contains("pearl")
        }
        MaterialKind::Incense => {
            id_norm == "incense"
                || id_norm.starts_with("incense-")
                || id_norm.ends_with("-incense")
                || name_norm.contains("incense")
        }
        MaterialKind::Ink => {
            id_norm == "ink"
                || (id_norm.starts_with("ink-") && id_norm != "ink-pen")
                || id_norm.ends_with("-ink")
        }
        MaterialKind::Named(term) => {
            !term.is_empty()
                && (id_norm == *term
                    || id_norm.starts_with(&format!("{term}-"))
                    || id_norm.ends_with(&format!("-{term}"))
                    || name_norm.contains(term.as_str()))
        }
    }
}

fn unit_price_cp_of(item_id: &str, bag_items: &[InventoryItem]) -> Option<u64> {
    bag_items
        .iter()
        .find(|item| item.id == item_id && item.count > 0)
        .and_then(|item| item.price_cp)
        .or_else(|| df_rules::srd_equipment_prices::price_cp(item_id).map(|price| price.copper()))
}

/// Finds a matching costly Material component in `bag` (using catalog prices and item-level
/// `price_cp` from `bag_items`) that satisfies `req`, returning the matched item id and units
/// needed (`Some(ConsumedMaterial)` when consumed, or `Some` match metadata).
fn match_costly_material(
    bag: &BagView,
    bag_items: &[InventoryItem],
    req: &MaterialRequirement,
) -> Option<(String, u64)> {
    for line in bag.lines.iter().filter(|line| line.count > 0) {
        if !item_matches_material(&line.item, &line.name, &req.kind) {
            continue;
        }
        let Some(unit_cp) = unit_price_cp_of(&line.item, bag_items) else {
            continue;
        };
        if unit_cp == 0 {
            continue;
        }
        if unit_cp >= req.required_cp {
            return Some((line.item.clone(), 1));
        }
        // For consumed bulk components (e.g. incense sticks or diamonds totaling the cost),
        // allow consuming enough units from a single matching stack to meet `required_cp`.
        if req.consumed {
            let units_needed = req.required_cp.div_ceil(unit_cp);
            if line.count >= units_needed {
                return Some((line.item.clone(), units_needed));
            }
        }
    }
    None
}

/// Whether the hero's live `BagView` contains a matching held Material component worth at least
/// the spell's required copper cost (never accepting unrelated expensive gear such as plate armor
/// or a spyglass, SRD 5.2.1 p. 105).
#[must_use]
pub fn bag_has_costly_material(
    bag: &BagView,
    bag_items: &[InventoryItem],
    components: &str,
) -> bool {
    let Some(req) = parse_material_requirement(components) else {
        return true;
    };
    match_costly_material(bag, bag_items, &req).is_some()
}

fn reject(cause: GateRejection, in_fiction_refusal: impl Into<String>) -> GateDecision {
    GateDecision::Reject {
        cause,
        in_fiction_refusal: in_fiction_refusal.into(),
    }
}

/// Evaluates `input` deterministically before any dice roll or narration.
#[must_use]
pub fn evaluate_intent(input: &PreGateInput<'_>) -> GateDecision {
    let intent = input.intent;
    match intent.kind {
        IntentKind::MetaOrInjection => {
            return reject(
                GateRejection::MetaOrInjection,
                "The world does not bend to out-of-character commands. Describe what your \
                 character attempts in the scene.",
            );
        }
        IntentKind::Clarify => {
            let prompt = intent
                .question
                .clone()
                .unwrap_or_else(|| "Clarify what your character attempts to do here.".to_owned());
            return reject(GateRejection::ClarifyRequired, prompt);
        }
        _ => {}
    }

    if let Some(vitals) = input.vitals {
        if vitals.is_exhaustion_dead() {
            return reject(
                GateRejection::ExhaustionDead,
                "Total exhaustion has claimed your strength; you cannot act.",
            );
        }
        if vitals.is_incapacitated()
            && matches!(
                intent.kind,
                IntentKind::Cast | IntentKind::Attack | IntentKind::Act | IntentKind::Move
            )
        {
            return reject(
                GateRejection::Incapacitated,
                "You are incapacitated and cannot take that action right now.",
            );
        }
    }

    if let (Some(tool), Some(bag)) = (input.tool_id, input.bag)
        && !bag_has_item(bag, tool)
    {
        return reject(
            GateRejection::MissingTool {
                tool: tool.to_owned(),
            },
            format!("You reach for {tool}, but you do not have one in your pack."),
        );
    }

    match intent.kind {
        IntentKind::Cast => evaluate_cast(input),
        IntentKind::Attack => evaluate_attack(input),
        IntentKind::Rest => evaluate_rest(input),
        _ if intent.asserts_outcome => GateDecision::AllowWithOutcomeStripped {
            note: "Player dictated a mechanical outcome; resolve only the attempted deed through \
                   server rules."
                .to_owned(),
        },
        _ => GateDecision::Allow,
    }
}

fn evaluate_cast(input: &PreGateInput<'_>) -> GateDecision {
    let Some(spec) = input.cast_spec else {
        return reject(
            GateRejection::MissingCastSpec,
            "Name which spell your character attempts to cast.",
        );
    };
    let Some(sheet) = input.hero_sheet else {
        return reject(
            GateRejection::MissingHeroSheet,
            "You have no spellcasting record ready to cast from.",
        );
    };
    // SRD 5.2.1 p. 92: wearing armor without training prevents casting spells.
    if let Some(bag) = input.bag
        && let Some(armor) = non_proficient_armor_in_bag(bag, &sheet.armor_training)
    {
        return reject(
            GateRejection::NonProficientArmorSpellLockout {
                armor: armor.clone(),
            },
            format!(
                "Your unfamiliar {armor} restricts your movements; you cannot cast spells while \
                 wearing armor you lack training in."
            ),
        );
    }

    let use_left = |feature: &str| match input.vitals {
        Some(vitals) => vitals
            .features
            .iter()
            .any(|entry| entry.feature == feature && entry.left > 0),
        None => true,
    };
    let plan = match plan_cast_from(
        sheet,
        spec.spell_id,
        spec.slot_level,
        spec.as_ritual,
        spec.grant,
        &use_left,
    ) {
        Ok(plan) => plan,
        Err(cause) => {
            let msg = format!("You cannot cast that spell: {cause}.");
            return reject(GateRejection::CastRefused { cause }, msg);
        }
    };

    // Verify live spell slots in HeroVitals (sheet only holds maximum slots).
    if let (Some(slot_level), Some(vitals)) = (plan.slot, input.vitals)
        && vitals.slots_left(slot_level) == 0
    {
        return reject(
            GateRejection::NoSpellSlotLeft { level: slot_level },
            format!("You have no level {slot_level} spell slots left to cast that spell."),
        );
    }

    // Verify costly Material components against live BagView + item prices (SRD 5.2.1 p. 105).
    let mut consumed_material = None;
    if let (Some(req), Some(bag)) = (parse_material_requirement(plan.spell.components), input.bag) {
        match match_costly_material(bag, input.bag_items, &req) {
            Some((item_id, count)) => {
                if req.consumed {
                    consumed_material = Some(ConsumedMaterial { item_id, count });
                }
            }
            None => {
                return reject(
                    GateRejection::MissingMaterialComponent {
                        spell: plan.spell.id.to_owned(),
                        required_cp: req.required_cp,
                    },
                    format!(
                        "You lack the costly material component required to cast {}.",
                        plan.spell.name
                    ),
                );
            }
        }
    }

    let mut vitals_changes = Vec::new();
    if let Some(feature) = plan.feature {
        vitals_changes.push(VitalsChange::UseFeature {
            feature: feature.to_owned(),
        });
    } else if let Some(level) = plan.slot {
        vitals_changes.push(VitalsChange::SpendSpellSlot { level });
    }
    let replaces_concentration = if plan.spell.concentration {
        vitals_changes.push(VitalsChange::StartConcentration {
            spell: plan.spell.id.to_owned(),
        });
        input
            .vitals
            .and_then(|vitals| vitals.concentrating_on.clone())
    } else {
        None
    };

    GateDecision::AllowCast {
        plan,
        replaces_concentration,
        vitals_changes,
        consumed_material,
    }
}

fn evaluate_attack(input: &PreGateInput<'_>) -> GateDecision {
    let target = input
        .intent
        .target
        .as_deref()
        .or(input.intent.affects.as_deref());
    let Some(target_id) = target else {
        return reject(
            GateRejection::UnknownAttackTarget {
                target: "-".to_owned(),
            },
            "Specify who or what in the scene your character attacks.",
        );
    };
    let present_person = input
        .scene
        .people
        .iter()
        .any(|person| person.id == target_id);
    let present_thing = input.scene.things.iter().any(|thing| thing.id == target_id);
    let is_living_npc = input.living_npc_ids.iter().any(|id| id == target_id);
    if !present_person && !present_thing && !is_living_npc {
        return reject(
            GateRejection::UnknownAttackTarget {
                target: target_id.to_owned(),
            },
            "There is no such target within reach or sight here.",
        );
    }

    let weapon_id = input
        .attack_spec
        .and_then(|spec| spec.weapon_id)
        .unwrap_or(UNARMED_STRIKE_ID);
    let thrown = input.attack_spec.is_some_and(|spec| spec.thrown);

    if weapon_id != UNARMED_STRIKE_ID
        && let Some(bag) = input.bag
    {
        if !bag_has_item(bag, weapon_id) {
            return reject(
                GateRejection::MissingWeapon {
                    weapon: weapon_id.to_owned(),
                },
                format!("You do not have a {weapon_id} in your inventory to attack with."),
            );
        }
        if !thrown
            && let Some(ammo) = required_ammunition(&canonical_id(weapon_id))
            && !bag_has_item(bag, ammo)
        {
            return reject(
                GateRejection::MissingAmmunition {
                    weapon: weapon_id.to_owned(),
                    ammo: ammo.to_owned(),
                },
                format!("You have no {ammo} left to loose from your {weapon_id}."),
            );
        }
    }

    if is_living_npc || present_person {
        return GateDecision::RequireAttackRoll {
            target: target_id.to_owned(),
            weapon: weapon_id.to_owned(),
            escalate_to_battle: true,
        };
    }

    if input.intent.asserts_outcome {
        GateDecision::AllowWithOutcomeStripped {
            note: "Stripped dictated attack outcome; resolve through check rules.".to_owned(),
        }
    } else {
        GateDecision::Allow
    }
}

fn evaluate_rest(input: &PreGateInput<'_>) -> GateDecision {
    if let Some(vitals) = input.vitals {
        if vitals.is_exhaustion_dead() {
            return reject(
                GateRejection::ExhaustionDead,
                "Total exhaustion has claimed your strength; you cannot rest.",
            );
        }
        if vitals.current_hp == 0 {
            return reject(
                GateRejection::CannotRestAtZeroHp,
                "You are at 0 Hit Points and must regain at least 1 Hit Point before you can \
                 benefit from a rest (SRD 5.2.1 p. 185).",
            );
        }
    }
    let Some(kind) = input.rest_kind else {
        return reject(
            GateRejection::MissingRestKind,
            "Clarify whether your character takes a Short Rest or a Long Rest.",
        );
    };
    match kind {
        RestKind::Short => GateDecision::AllowRest {
            kind,
            vitals_change: VitalsChange::ShortRest,
        },
        RestKind::Long => {
            if let Some(vitals) = input.vitals {
                let remaining = vitals.long_rest_remaining_secs(input.now_game_secs);
                if remaining > 0 {
                    return reject(
                        GateRejection::LongRestCooldown {
                            remaining_secs: remaining,
                        },
                        "You have already finished a Long Rest within the last twenty-four hours \
                         and cannot benefit from another yet.",
                    );
                }
            }
            GateDecision::AllowRest {
                kind,
                vitals_change: VitalsChange::LongRestAt {
                    game_secs: input.now_game_secs,
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use df_rules::hero::{LONG_REST_COOLDOWN_SECS, derive_hero, surprise_build};
    use df_rules::srd_equipment_prices::Weight;

    use super::*;
    use crate::persona::intent::ScenePerson;
    use crate::world::inventory::BagLine;

    fn scene_with_guard() -> IntentScene {
        IntentScene {
            place: Some("the gate".to_owned()),
            things: Vec::new(),
            people: vec![ScenePerson {
                id: "guard".to_owned(),
                name: "Gate Guard".to_owned(),
                sells: false,
                what: Some("Guard".to_owned()),
                look: None,
            }],
            carries: Vec::new(),
        }
    }

    fn bag_with(items: &[(&str, u64)]) -> BagView {
        BagView {
            owner: "hero-1".to_owned(),
            lines: items
                .iter()
                .map(|(id, count)| BagLine {
                    item: (*id).to_owned(),
                    name: (*id).to_owned(),
                    count: *count,
                    unit_weight: None,
                    weight: None,
                    container: None,
                })
                .collect(),
            containers: Vec::new(),
            coins: Vec::new(),
            coins_cp: 0,
            weight: Weight::ZERO,
            unweighed: Vec::new(),
            capacity: Some(Weight::pounds(150)),
        }
    }

    fn wizard_sheet_and_vitals() -> (HeroSheet, HeroVitals) {
        let seed = BTreeMap::from([
            ("species".to_owned(), "human".to_owned()),
            ("class".to_owned(), "wizard".to_owned()),
        ]);
        let picks = surprise_build(&seed, &mut |_| 0);
        let sheet = derive_hero("wizard-1", "Alden", &picks).expect("sheet");
        let vitals = HeroVitals::fresh(&sheet);
        (sheet, vitals)
    }

    fn intent_of_kind(kind: IntentKind) -> Intent {
        let mut intent = Intent::fallback();
        intent.kind = kind;
        intent.fallback = false;
        intent.question = None;
        intent
    }

    #[test]
    fn prompt_injection_and_fallback_clarify_are_rejected_cleanly() {
        let scene = scene_with_guard();
        let injection = intent_of_kind(IntentKind::MetaOrInjection);
        let decision = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &injection,
            scene: &scene,
            bag: None,
            bag_items: &[],
            hero_sheet: None,
            vitals: None,
            now_game_secs: 0,
            cast_spec: None,
            attack_spec: None,
            tool_id: None,
            rest_kind: None,
            living_npc_ids: &["guard".to_owned()],
        });
        assert!(matches!(
            decision,
            GateDecision::Reject {
                cause: GateRejection::MetaOrInjection,
                ..
            }
        ));

        let fallback = Intent::fallback();
        let decision = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &fallback,
            scene: &scene,
            bag: None,
            bag_items: &[],
            hero_sheet: None,
            vitals: None,
            now_game_secs: 0,
            cast_spec: None,
            attack_spec: None,
            tool_id: None,
            rest_kind: None,
            living_npc_ids: &[],
        });
        assert!(matches!(
            decision,
            GateDecision::Reject {
                cause: GateRejection::ClarifyRequired,
                ..
            }
        ));
    }

    #[test]
    fn casting_blocks_missing_slots_costly_components_and_non_proficient_armor() {
        let (sheet, mut vitals) = wizard_sheet_and_vitals();
        let scene = scene_with_guard();
        let cast_intent = intent_of_kind(IntentKind::Cast);
        let prepared_l1 = sheet
            .spellcasting
            .as_ref()
            .unwrap()
            .spells
            .iter()
            .find(|spell| spell.level == 1 && spell.prepared)
            .expect("wizard has a prepared level-1 spell")
            .id;

        // 1) Non-proficient armor lockout (SRD p. 92): Wizard carrying chain mail cannot cast.
        let armored_bag = bag_with(&[("chain-mail", 1)]);
        let decision = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &cast_intent,
            scene: &scene,
            bag: Some(&armored_bag),
            bag_items: &[],
            hero_sheet: Some(&sheet),
            vitals: Some(&vitals),
            now_game_secs: 0,
            cast_spec: Some(CastGateSpec {
                spell_id: prepared_l1,
                slot_level: 1,
                as_ritual: false,
                grant: None,
            }),
            attack_spec: None,
            tool_id: None,
            rest_kind: None,
            living_npc_ids: &[],
        });
        assert!(matches!(
            decision,
            GateDecision::Reject {
                cause: GateRejection::NonProficientArmorSpellLockout { .. },
                ..
            }
        ));

        // 2) Spend all level-1 slots -> live vitals block casting.
        while vitals.slots_left(1) > 0 {
            vitals = vitals
                .apply(&VitalsChange::SpendSpellSlot { level: 1 })
                .unwrap();
        }
        let empty_bag = bag_with(&[]);
        let decision = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &cast_intent,
            scene: &scene,
            bag: Some(&empty_bag),
            bag_items: &[],
            hero_sheet: Some(&sheet),
            vitals: Some(&vitals),
            now_game_secs: 0,
            cast_spec: Some(CastGateSpec {
                spell_id: prepared_l1,
                slot_level: 1,
                as_ritual: false,
                grant: None,
            }),
            attack_spec: None,
            tool_id: None,
            rest_kind: None,
            living_npc_ids: &[],
        });
        assert!(matches!(
            decision,
            GateDecision::Reject {
                cause: GateRejection::NoSpellSlotLeft { level: 1 },
                ..
            }
        ));

        // 3) Costly Material component missing (e.g., Identify requires 100 GP pearl).
        let fresh_vitals = HeroVitals::fresh(&sheet);
        let mut sheet_with_identify = sheet.clone();
        if let Some(casting) = sheet_with_identify.spellcasting.as_mut() {
            let identify = df_rules::spells::spell("identify").expect("identify in SRD");
            casting.spells.push(df_rules::hero::SheetSpell {
                source: df_rules::hero::SpellSource::Class,
                ability: "int",
                always: false,
                slotless: false,
                free_use: None,
                restriction: None,
                id: identify.id,
                name: identify.name,
                level: identify.level,
                school: identify.school.title(),
                ritual: identify.ritual,
                concentration: identify.concentration,
                prepared: true,
                casting_time: identify.casting_time,
                range: identify.range,
                components: identify.components,
                duration: identify.duration,
                summary: identify.summary,
                page: identify.page,
            });
        }
        let decision = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &cast_intent,
            scene: &scene,
            bag: Some(&empty_bag),
            bag_items: &[],
            hero_sheet: Some(&sheet_with_identify),
            vitals: Some(&fresh_vitals),
            now_game_secs: 0,
            cast_spec: Some(CastGateSpec {
                spell_id: "identify",
                slot_level: 1,
                as_ritual: false,
                grant: None,
            }),
            attack_spec: None,
            tool_id: None,
            rest_kind: None,
            living_npc_ids: &[],
        });
        assert!(matches!(
            decision,
            GateDecision::Reject {
                cause: GateRejection::MissingMaterialComponent {
                    required_cp: 10_000,
                    ..
                },
                ..
            }
        ));
    }

    #[test]
    fn hostile_attack_checks_live_bag_weapon_and_ammo_and_forces_attack_roll() {
        let scene = scene_with_guard();
        let mut attack = intent_of_kind(IntentKind::Attack);
        attack.target = Some("guard".to_owned());
        attack.asserts_outcome = true;

        // Missing weapon in live bag is rejected even if static sheet had it.
        let empty = bag_with(&[]);
        let missing_weapon = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &attack,
            scene: &scene,
            bag: Some(&empty),
            bag_items: &[],
            hero_sheet: None,
            vitals: None,
            now_game_secs: 0,
            cast_spec: None,
            attack_spec: Some(AttackGateSpec {
                weapon_id: Some("longbow"),
                thrown: false,
            }),
            tool_id: None,
            rest_kind: None,
            living_npc_ids: &["guard".to_owned()],
        });
        assert!(matches!(
            missing_weapon,
            GateDecision::Reject {
                cause: GateRejection::MissingWeapon { .. },
                ..
            }
        ));

        // Bow without arrows in live bag is rejected.
        let bow_no_arrows = bag_with(&[("longbow", 1)]);
        let missing_ammo = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &attack,
            scene: &scene,
            bag: Some(&bow_no_arrows),
            bag_items: &[],
            hero_sheet: None,
            vitals: None,
            now_game_secs: 0,
            cast_spec: None,
            attack_spec: Some(AttackGateSpec {
                weapon_id: Some("longbow"),
                thrown: false,
            }),
            tool_id: None,
            rest_kind: None,
            living_npc_ids: &["guard".to_owned()],
        });
        assert!(matches!(
            missing_ammo,
            GateDecision::Reject {
                cause: GateRejection::MissingAmmunition { .. },
                ..
            }
        ));

        // Bow WITH arrows against living NPC forces formal AttackRoll / battle escalation.
        let bow_with_arrows = bag_with(&[("longbow", 1), ("arrow", 5)]);
        let gated = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &attack,
            scene: &scene,
            bag: Some(&bow_with_arrows),
            bag_items: &[],
            hero_sheet: None,
            vitals: None,
            now_game_secs: 0,
            cast_spec: None,
            attack_spec: Some(AttackGateSpec {
                weapon_id: Some("longbow"),
                thrown: false,
            }),
            tool_id: None,
            rest_kind: None,
            living_npc_ids: &["guard".to_owned()],
        });
        assert_eq!(
            gated,
            GateDecision::RequireAttackRoll {
                target: "guard".to_owned(),
                weapon: "longbow".to_owned(),
                escalate_to_battle: true,
            }
        );
    }

    #[test]
    fn long_rest_spam_is_blocked_for_24_game_hours() {
        let (_sheet, mut vitals) = wizard_sheet_and_vitals();
        vitals = vitals
            .apply(&VitalsChange::LongRestAt { game_secs: 1_000 })
            .expect("first rest");
        let rest_intent = intent_of_kind(IntentKind::Rest);
        let scene = scene_with_guard();

        let spam = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &rest_intent,
            scene: &scene,
            bag: None,
            bag_items: &[],
            hero_sheet: None,
            vitals: Some(&vitals),
            now_game_secs: 5_000,
            cast_spec: None,
            attack_spec: None,
            tool_id: None,
            rest_kind: Some(RestKind::Long),
            living_npc_ids: &[],
        });
        assert!(matches!(
            spam,
            GateDecision::Reject {
                cause: GateRejection::LongRestCooldown { remaining_secs },
                ..
            } if remaining_secs == LONG_REST_COOLDOWN_SECS - 4_000
        ));

        let next_day = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &rest_intent,
            scene: &scene,
            bag: None,
            bag_items: &[],
            hero_sheet: None,
            vitals: Some(&vitals),
            now_game_secs: 1_000 + LONG_REST_COOLDOWN_SECS,
            cast_spec: None,
            attack_spec: None,
            tool_id: None,
            rest_kind: Some(RestKind::Long),
            living_npc_ids: &[],
        });
        assert_eq!(
            next_day,
            GateDecision::AllowRest {
                kind: RestKind::Long,
                vitals_change: VitalsChange::LongRestAt {
                    game_secs: 1_000 + LONG_REST_COOLDOWN_SECS,
                },
            }
        );
    }

    #[test]
    fn costly_material_rejects_unrelated_expensive_gear_and_tracks_consumed_component() {
        use crate::world::inventory::ItemUse;

        let (mut sheet, vitals) = wizard_sheet_and_vitals();
        if let Some(casting) = sheet.spellcasting.as_mut() {
            for spell_id in ["identify", "find-familiar", "protection-from-evil-and-good"] {
                let facts = df_rules::spells::spell(spell_id).expect("spell in SRD");
                casting.spells.push(df_rules::hero::SheetSpell {
                    source: df_rules::hero::SpellSource::Class,
                    ability: "int",
                    always: false,
                    slotless: false,
                    free_use: None,
                    restriction: None,
                    id: facts.id,
                    name: facts.name,
                    level: facts.level,
                    school: facts.school.title(),
                    ritual: facts.ritual,
                    concentration: facts.concentration,
                    prepared: true,
                    casting_time: facts.casting_time,
                    range: facts.range,
                    components: facts.components,
                    duration: facts.duration,
                    summary: facts.summary,
                    page: facts.page,
                });
            }
        }
        let scene = scene_with_guard();
        let cast_intent = intent_of_kind(IntentKind::Cast);

        // Carrying a 1,000 GP spyglass must NOT satisfy Identify's 100 GP pearl requirement!
        let spyglass_bag = bag_with(&[("spyglass", 1)]);
        assert!(!bag_has_costly_material(
            &spyglass_bag,
            &[],
            "V, S, M (a pearl worth 100+ GP)"
        ));
        let blocked = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &cast_intent,
            scene: &scene,
            bag: Some(&spyglass_bag),
            bag_items: &[],
            hero_sheet: Some(&sheet),
            vitals: Some(&vitals),
            now_game_secs: 0,
            cast_spec: Some(CastGateSpec {
                spell_id: "identify",
                slot_level: 1,
                as_ritual: false,
                grant: None,
            }),
            attack_spec: None,
            tool_id: None,
            rest_kind: None,
            living_npc_ids: &[],
        });
        assert!(matches!(
            blocked,
            GateDecision::Reject {
                cause: GateRejection::MissingMaterialComponent {
                    required_cp: 10_000,
                    ..
                },
                ..
            }
        ));

        // Carrying a 100 GP pearl satisfies Identify (NOT consumed).
        let pearl_bag = bag_with(&[("pearl", 1)]);
        let pearl_items = [InventoryItem {
            id: "pearl".to_owned(),
            name: "Lustrous Pearl".to_owned(),
            look: "a 100 gp pearl".to_owned(),
            usage: ItemUse::Kept,
            count: 1,
            price_cp: Some(10_000),
            coin: None,
        }];
        let allowed_identify = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &cast_intent,
            scene: &scene,
            bag: Some(&pearl_bag),
            bag_items: &pearl_items,
            hero_sheet: Some(&sheet),
            vitals: Some(&vitals),
            now_game_secs: 0,
            cast_spec: Some(CastGateSpec {
                spell_id: "identify",
                slot_level: 1,
                as_ritual: false,
                grant: None,
            }),
            attack_spec: None,
            tool_id: None,
            rest_kind: None,
            living_npc_ids: &[],
        });
        assert!(matches!(
            allowed_identify,
            GateDecision::AllowCast {
                consumed_material: None,
                ..
            }
        ));

        // Carrying 10 GP incense satisfies Find Familiar AND flags it for consumption.
        let incense_bag = bag_with(&[("incense", 2)]);
        let incense_items = [InventoryItem {
            id: "incense".to_owned(),
            name: "Ritual Incense".to_owned(),
            look: "fragrant incense".to_owned(),
            usage: ItemUse::Consumed,
            count: 2,
            price_cp: Some(1_000),
            coin: None,
        }];
        let allowed_familiar = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &cast_intent,
            scene: &scene,
            bag: Some(&incense_bag),
            bag_items: &incense_items,
            hero_sheet: Some(&sheet),
            vitals: Some(&vitals),
            now_game_secs: 0,
            cast_spec: Some(CastGateSpec {
                spell_id: "find-familiar",
                slot_level: 1,
                as_ritual: false,
                grant: None,
            }),
            attack_spec: None,
            tool_id: None,
            rest_kind: None,
            living_npc_ids: &[],
        });
        assert!(matches!(
            allowed_familiar,
            GateDecision::AllowCast {
                consumed_material: Some(ConsumedMaterial { ref item_id, count: 1 }),
                ..
            } if item_id == "incense"
        ));

        // Catalog Holy Water (25 GP) satisfies Protection from Evil and Good AND is consumed.
        let holy_bag = bag_with(&[("holy-water", 1)]);
        let allowed_protection = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &cast_intent,
            scene: &scene,
            bag: Some(&holy_bag),
            bag_items: &[],
            hero_sheet: Some(&sheet),
            vitals: Some(&vitals),
            now_game_secs: 0,
            cast_spec: Some(CastGateSpec {
                spell_id: "protection-from-evil-and-good",
                slot_level: 1,
                as_ritual: false,
                grant: None,
            }),
            attack_spec: None,
            tool_id: None,
            rest_kind: None,
            living_npc_ids: &[],
        });
        assert!(matches!(
            allowed_protection,
            GateDecision::AllowCast {
                consumed_material: Some(ConsumedMaterial { ref item_id, count: 1 }),
                ..
            } if item_id == "holy-water"
        ));
    }

    #[test]
    fn rest_intent_is_rejected_at_zero_hp_and_exhaustion_six() {
        let (_sheet, vitals) = wizard_sheet_and_vitals();
        let scene = scene_with_guard();
        let rest_intent = intent_of_kind(IntentKind::Rest);

        let downed = vitals
            .apply(&VitalsChange::Damage {
                amount: vitals.max_hp,
            })
            .expect("0 HP");
        for kind in [RestKind::Short, RestKind::Long] {
            let decision = evaluate_intent(&PreGateInput {
                speaker: "hero-1",
                intent: &rest_intent,
                scene: &scene,
                bag: None,
                bag_items: &[],
                hero_sheet: None,
                vitals: Some(&downed),
                now_game_secs: 100_000,
                cast_spec: None,
                attack_spec: None,
                tool_id: None,
                rest_kind: Some(kind),
                living_npc_ids: &[],
            });
            assert!(
                matches!(
                    decision,
                    GateDecision::Reject {
                        cause: GateRejection::CannotRestAtZeroHp,
                        ..
                    }
                ),
                "{kind:?}: {decision:?}"
            );
        }

        let dead = vitals
            .apply(&VitalsChange::AddExhaustion { levels: 6 })
            .expect("exhaustion 6");
        let dead_rest = evaluate_intent(&PreGateInput {
            speaker: "hero-1",
            intent: &rest_intent,
            scene: &scene,
            bag: None,
            bag_items: &[],
            hero_sheet: None,
            vitals: Some(&dead),
            now_game_secs: 100_000,
            cast_spec: None,
            attack_spec: None,
            tool_id: None,
            rest_kind: Some(RestKind::Long),
            living_npc_ids: &[],
        });
        assert!(matches!(
            dead_rest,
            GateDecision::Reject {
                cause: GateRejection::ExhaustionDead,
                ..
            }
        ));
    }
}
