//! Pure SRD 5.2.1 physical bounds, armor proficiency lockouts, ranged ammunition requirements,
//! and structured spell material component cost extraction.
//!
//! Owns deterministic calculations derived strictly from `HeroSheet`, `HeroVitals`, and catalog
//! entries so tabletop gates and check judges share one rules surface. Never reads player text or
//! performs I/O.

use serde::{Deserialize, Serialize};

use super::sheet::HeroSheet;
use super::vitals::{HeroVitals, MAX_EXHAUSTION};
use crate::srd_equipment_prices::EquipmentCategory;

/// Computed SRD 5.2.1 physical limits for a hero, injected into check judges so physically
/// impossible deeds (e.g., 500-foot jumps or lifting mountains) are rejected deterministically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeroPhysicalBounds {
    pub strength: u8,
    pub strength_modifier: i8,
    /// Running Long Jump distance in feet: Strength score (SRD 5.2.1 p. 185).
    pub long_jump_ft: u16,
    /// Standing Long Jump distance in feet: half Strength score (SRD 5.2.1 p. 185).
    pub standing_long_jump_ft: u16,
    /// Running High Jump height in feet: 3 + Strength modifier, minimum 0 (SRD 5.2.1 p. 183).
    pub high_jump_ft: u16,
    /// Standing High Jump height in feet: half running high jump (SRD 5.2.1 p. 183).
    pub standing_high_jump_ft: u16,
    /// Carrying capacity in pounds: Strength * 15 (SRD 5.2.1 p. 178).
    pub carry_lb: u32,
    /// Push, drag, or lift limit in pounds: Strength * 30 (SRD 5.2.1 p. 178).
    pub lift_lb: u32,
    /// Current walking speed in feet after Exhaustion penalty (`-5 * level`, SRD 5.2.1 p. 181).
    pub walk_speed_ft: u16,
    /// Current flying speed in feet (0 unless granted by a feature or active effect).
    pub fly_speed_ft: u16,
    /// Active SRD 5.2.1 Exhaustion level (0..=6).
    pub exhaustion: u8,
    /// SRD 5.2.1 Exhaustion D20 Test penalty (`-2 * exhaustion`).
    pub exhaustion_d20_penalty: i16,
}

impl HeroPhysicalBounds {
    /// Computes SRD 5.2.1 physical bounds from Strength score, Strength modifier, base walking
    /// speed, flying speed, and Exhaustion level (0..=6).
    #[must_use]
    pub fn from_stats(
        strength: u8,
        strength_modifier: i8,
        base_speed_ft: u16,
        fly_speed_ft: u16,
        exhaustion: u8,
    ) -> Self {
        let clamped_exhaustion = exhaustion.min(MAX_EXHAUSTION);
        let speed_penalty = 5_u16.saturating_mul(u16::from(clamped_exhaustion));
        let long_jump_ft = u16::from(strength);
        let high_jump_ft =
            u16::try_from((3_i16 + i16::from(strength_modifier)).max(0)).unwrap_or(0);
        Self {
            strength,
            strength_modifier,
            long_jump_ft,
            standing_long_jump_ft: long_jump_ft / 2,
            high_jump_ft,
            standing_high_jump_ft: high_jump_ft / 2,
            carry_lb: u32::from(strength).saturating_mul(15),
            lift_lb: u32::from(strength).saturating_mul(30),
            walk_speed_ft: base_speed_ft.saturating_sub(speed_penalty),
            fly_speed_ft: fly_speed_ft.saturating_sub(speed_penalty),
            exhaustion: clamped_exhaustion,
            exhaustion_d20_penalty: -2_i16 * i16::from(clamped_exhaustion),
        }
    }

    /// Computes SRD 5.2.1 physical bounds from a derived `HeroSheet` and optional live vitals.
    #[must_use]
    pub fn from_sheet(sheet: &HeroSheet, vitals: Option<&HeroVitals>) -> Self {
        let exhaustion = vitals.map_or(0, |v| v.exhaustion);
        Self::from_stats(
            sheet.ability_scores.strength,
            sheet.ability_modifiers.strength,
            sheet.speed_feet.unwrap_or(30),
            0,
            exhaustion,
        )
    }

    /// Estimates an ability score from a modifier when only the modifier is available on a
    /// lightweight check sheet (`10 + 2 * mod`, clamped to `1..=30`).
    #[must_use]
    pub fn score_from_modifier(modifier: i8) -> u8 {
        let estimated = 10_i16 + 2_i16 * i16::from(modifier);
        u8::try_from(estimated.clamp(1, 30)).unwrap_or(10)
    }
}

/// Whether `armor_training` from a `HeroSheet` grants training in `category` (SRD 5.2.1 p. 92).
/// Non-armor categories always return `true`.
#[must_use]
pub fn armor_proficiency_allows(armor_training: &[String], category: EquipmentCategory) -> bool {
    let needed = match category {
        EquipmentCategory::LightArmor => "light",
        EquipmentCategory::MediumArmor => "medium",
        EquipmentCategory::HeavyArmor => "heavy",
        EquipmentCategory::Shield => "shield",
        _ => return true,
    };
    armor_training.iter().any(|entry| {
        let lower = entry.to_ascii_lowercase();
        lower != "none" && lower.contains(needed)
    })
}

/// The catalog ammunition item id required to fire `weapon_id`, or `None` for melee / thrown
/// weapons that do not consume separate ammunition (SRD 5.2.1 pp. 91, 96).
#[must_use]
pub fn required_ammunition(weapon_id: &str) -> Option<&'static str> {
    match weapon_id {
        "shortbow" | "longbow" => Some("arrow"),
        "light-crossbow" | "heavy-crossbow" | "hand-crossbow" => Some("bolt"),
        "sling" => Some("sling-bullet"),
        "blowgun" => Some("blowgun-needle"),
        "pistol" | "musket" => Some("firearm-bullet"),
        _ => None,
    }
}

/// Extracts the minimum copper-piece cost of a costly Material component from a structured SRD
/// catalog `SpellFacts::components` string (e.g., `"V, S, M (a diamond worth 50+ GP)"` ->
/// `Some(5000)`). Returns `None` when the spell has no costly Material component.
///
/// Parses the structured SRD catalog format only, never free-form player text.
#[must_use]
pub fn costly_material_cp(components: &str) -> Option<u64> {
    let (_, detail) = components.split_once('(')?;
    let detail = detail.trim_end_matches(')');
    let tokens: Vec<&str> = detail.split_whitespace().collect();
    for pair in tokens.windows(2) {
        let raw_amount = pair[0]
            .trim_matches(|ch: char| !ch.is_ascii_digit() && ch != ',')
            .replace(',', "");
        if raw_amount.is_empty() {
            continue;
        }
        let Ok(amount) = raw_amount.parse::<u64>() else {
            continue;
        };
        let unit = pair[1]
            .trim_matches(|ch: char| !ch.is_ascii_alphabetic())
            .to_ascii_lowercase();
        let multiplier = match unit.as_str() {
            "cp" => 1_u64,
            "sp" => 10_u64,
            "ep" => 50_u64,
            "gp" => 100_u64,
            "pp" => 1_000_u64,
            _ => continue,
        };
        return amount.checked_mul(multiplier);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_bounds_match_srd_formulas_and_exhaustion_penalties() {
        let bounds = HeroPhysicalBounds::from_stats(16, 3, 30, 0, 2);
        assert_eq!(bounds.long_jump_ft, 16);
        assert_eq!(bounds.standing_long_jump_ft, 8);
        assert_eq!(bounds.high_jump_ft, 6);
        assert_eq!(bounds.standing_high_jump_ft, 3);
        assert_eq!(bounds.carry_lb, 240);
        assert_eq!(bounds.lift_lb, 480);
        assert_eq!(bounds.walk_speed_ft, 20);
        assert_eq!(bounds.fly_speed_ft, 0);
        assert_eq!(bounds.exhaustion, 2);
        assert_eq!(bounds.exhaustion_d20_penalty, -4);

        let weak = HeroPhysicalBounds::from_stats(4, -4, 25, 0, 6);
        assert_eq!(weak.high_jump_ft, 0);
        assert_eq!(weak.walk_speed_ft, 0);
        assert_eq!(weak.exhaustion_d20_penalty, -12);
    }

    #[test]
    fn armor_proficiency_checks_match_srd_categories() {
        let wizard = vec!["None".to_owned()];
        assert!(!armor_proficiency_allows(
            &wizard,
            EquipmentCategory::LightArmor
        ));
        assert!(!armor_proficiency_allows(
            &wizard,
            EquipmentCategory::HeavyArmor
        ));
        assert!(armor_proficiency_allows(
            &wizard,
            EquipmentCategory::AdventuringGear
        ));

        let fighter = vec![
            "Light armor".to_owned(),
            "Medium armor".to_owned(),
            "Heavy armor".to_owned(),
            "Shields".to_owned(),
        ];
        assert!(armor_proficiency_allows(
            &fighter,
            EquipmentCategory::HeavyArmor
        ));
        assert!(armor_proficiency_allows(
            &fighter,
            EquipmentCategory::Shield
        ));
    }

    #[test]
    fn costly_material_component_cost_parses_structured_srd_catalog_strings() {
        assert_eq!(
            costly_material_cp("V, S, M (a diamond worth 50+ GP)"),
            Some(5_000)
        );
        assert_eq!(
            costly_material_cp("V, S, M (a pearl worth 100+ GP and an owl feather)"),
            Some(10_000)
        );
        assert_eq!(
            costly_material_cp("V, S, M (incense worth 10+ GP, consumed)"),
            Some(1_000)
        );
        assert_eq!(costly_material_cp("V, S, M (a pinch of soot)"), None);
        assert_eq!(costly_material_cp("V, S"), None);
    }

    #[test]
    fn required_ammunition_maps_ranged_weapons_only() {
        assert_eq!(required_ammunition("longbow"), Some("arrow"));
        assert_eq!(required_ammunition("light-crossbow"), Some("bolt"));
        assert_eq!(required_ammunition("sling"), Some("sling-bullet"));
        assert_eq!(required_ammunition("longsword"), None);
        assert_eq!(required_ammunition("dagger"), None);
    }
}
