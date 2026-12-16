use crate::tactical::{Cell, CombatantSpec, CreatureKind, DamageType};

use super::damage::{DamageDefenses, apply_typed_defenses, source_damage_defenses};

mod typed_damage_tests {
    use super::*;

    fn defenses_for(id: &str) -> DamageDefenses<'static> {
        let spec = CombatantSpec::creature(1, id, Cell(1, 1), 0).unwrap();
        source_damage_defenses(&spec)
    }

    #[test]
    fn srd_521_p16_p278_ritual_sickle_parts_meet_defenses_independently() {
        let parts = [(DamageType::Slashing, 5), (DamageType::Necrotic, 1)];
        assert_eq!(
            apply_typed_defenses(
                parts,
                DamageDefenses {
                    resistances: &[DamageType::Slashing],
                    immunities: &[],
                    vulnerabilities: &[],
                }
            ),
            [2, 1]
        );
        assert_eq!(
            apply_typed_defenses(
                parts,
                DamageDefenses {
                    resistances: &[],
                    immunities: &[DamageType::Necrotic],
                    vulnerabilities: &[],
                }
            ),
            [5, 0]
        );
        assert_eq!(
            apply_typed_defenses(parts, defenses_for("skeleton")),
            [5, 1]
        );
        assert_eq!(
            apply_typed_defenses(
                parts,
                DamageDefenses {
                    resistances: &[DamageType::Slashing],
                    immunities: &[],
                    vulnerabilities: &[DamageType::Slashing],
                }
            ),
            [5, 1]
        );
    }

    #[test]
    fn srd_521_p325_p343_catalog_defenses_cover_bludgeoning_and_poison() {
        let parts = [(DamageType::Bludgeoning, 3), (DamageType::Poison, 1)];
        assert_eq!(
            apply_typed_defenses(parts, defenses_for("skeleton")),
            [6, 0]
        );
        assert_eq!(apply_typed_defenses(parts, defenses_for("zombie")), [3, 0]);
    }

    #[test]
    fn srd_521_p84_dwarven_resilience_halves_poison_damage() {
        let mut dwarf = CombatantSpec::creature(1, "giant-weasel", Cell(1, 1), 0).unwrap();
        dwarf.kind = CreatureKind::Hero;
        dwarf.species = Some(crate::local_journey::HeroSpecies::Dwarf);

        assert_eq!(
            apply_typed_defenses(
                [(DamageType::Poison, 5), (DamageType::Necrotic, 1)],
                source_damage_defenses(&dwarf),
            ),
            [2, 1]
        );
    }
}
