//! The SRD content files: the bundled ones build the ruleset, and a malformed file is refused
//! whole with its typed reason.
use serde_json::{Value, json};

use crate::hero::{HeroBackground, HeroClass, HeroContentError, HeroFile};
use crate::local_journey::HeroSpecies;
use crate::srd::fixture::{self, MANIFEST};
use crate::srd::{ContentKind, Manifest, Ruleset, SrdContentError, SrdTexts};

fn edited(text: &str, edit: impl FnOnce(&mut Value)) -> String {
    let mut value: Value = serde_json::from_str(text).unwrap();
    edit(&mut value);
    value.to_string()
}

/// The bundled manifest re-pinned to the digest of `texts` (a changed catalog, deliberately
/// re-pinned by its owner).
fn pinned_to(texts: &SrdTexts) -> Manifest {
    let digest = format!("{:016x}", crate::srd::files_digest(texts));
    Manifest::parse(&edited(MANIFEST, |file| {
        file["content_digest"] = json!(digest);
    }))
    .unwrap()
}

fn refused(texts: &SrdTexts) -> SrdContentError {
    Ruleset::from_texts(&fixture::manifest(), texts).unwrap_err()
}

fn hero_error(texts: &SrdTexts) -> HeroContentError {
    match refused(texts) {
        SrdContentError::Hero(error) => error,
        other => panic!("expected a hero content refusal, got {other}"),
    }
}

#[test]
fn the_bundled_manifest_names_one_file_for_every_kind_and_they_build_the_ruleset() {
    let manifest = fixture::manifest();
    for kind in ContentKind::ALL {
        assert!(!manifest.file(*kind).is_empty(), "{}", kind.key());
    }
    assert!(Ruleset::from_texts(&fixture::manifest(), &fixture::texts()).is_ok());
}

#[test]
fn a_malformed_manifest_is_refused_with_its_reason() {
    assert!(matches!(
        Manifest::parse("not json"),
        Err(SrdContentError::ManifestUnreadable { .. })
    ));
    let without = edited(MANIFEST, |file| {
        file["files"].as_object_mut().unwrap().remove("kits");
    });
    assert_eq!(
        Manifest::parse(&without),
        Err(SrdContentError::ManifestMissing {
            kind: ContentKind::Kits
        })
    );
    let unknown = edited(MANIFEST, |file| {
        file["files"]["wands"] = json!("wands.json")
    });
    assert!(matches!(
        Manifest::parse(&unknown),
        Err(SrdContentError::ManifestUnknownKind { key }) if key == "wands"
    ));
    for name in ["../spells.json", "sub/spells.json", "", ".."] {
        let path = edited(MANIFEST, |file| file["files"]["spells"] = json!(name));
        assert!(
            matches!(
                Manifest::parse(&path),
                Err(SrdContentError::ManifestNotAFileName {
                    kind: ContentKind::Spells,
                    ..
                })
            ),
            "{name}"
        );
    }
}

#[test]
fn the_class_rows_carry_the_level_one_facts_the_rules_read() {
    let fighter = HeroClass::Fighter;
    assert_eq!(fighter.mastery_count(), 3);
    assert_eq!(fighter.hit_die().sides(), 10);
    assert_eq!(fighter.kits().len(), 3);
    assert_eq!(HeroClass::Bard.skill_options().len(), 18);
    assert_eq!(HeroClass::Rogue.skill_count(), 4);
    let ranger = HeroClass::Ranger.casting().unwrap();
    assert_eq!(ranger.always_prepared, ["hunters-mark"]);
    assert!(HeroClass::Wizard.casting().unwrap().spellbook);
    assert!(HeroClass::Warlock.casting().unwrap().pact);
    assert!(HeroClass::Monk.casting().is_none());
}

#[test]
fn the_background_and_species_rows_carry_their_grants() {
    assert!(HeroBackground::Soldier.srd().is_some());
    assert!(HeroBackground::Farmer.srd().is_none());
    assert_eq!(crate::hero::HeroClass::Cleric.kits()[0].gold_gp, 7);
    let tiefling = crate::srd::ruleset().hero().species(HeroSpecies::Tiefling);
    assert_eq!(tiefling.cantrips, ["thaumaturgy"]);
    assert_eq!(tiefling.lineages.len(), 3);
}

#[test]
fn a_class_file_that_is_malformed_is_refused_with_its_reason() {
    let mut texts = fixture::texts();
    texts.classes = "{".to_owned();
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::Unreadable {
            file: HeroFile::Classes,
            ..
        }
    ));

    let mut texts = fixture::texts();
    texts.classes = edited(fixture::CLASSES, |file| {
        file["classes"][0]["saving_throws"][0] = json!("luck");
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::UnknownId { field: "ability", id, .. } if id == "luck"
    ));

    let mut texts = fixture::texts();
    texts.classes = edited(fixture::CLASSES, |file| {
        file["classes"][0]["skill_count"] = json!(99);
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::InvalidRow {
            field: "skill_count",
            ..
        }
    ));

    let mut texts = fixture::texts();
    texts.classes = edited(fixture::CLASSES, |file| {
        file["classes"].as_array_mut().unwrap().pop();
    });
    assert_eq!(
        hero_error(&texts),
        HeroContentError::MissingRow {
            file: HeroFile::Classes,
            row: "wizard".to_owned()
        }
    );

    let mut texts = fixture::texts();
    texts.classes = edited(fixture::CLASSES, |file| {
        let first = file["classes"][0].clone();
        file["classes"].as_array_mut().unwrap().push(first);
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::DuplicateRow {
            file: HeroFile::Classes,
            ..
        }
    ));

    let mut texts = fixture::texts();
    texts.classes = edited(fixture::CLASSES, |file| {
        file["classes"][3]["casting"]["always_prepared"][0] = json!("no-such-spell");
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::UnknownId {
            field: "always_prepared",
            ..
        }
    ));

    let mut texts = fixture::texts();
    texts.classes = edited(fixture::CLASSES, |file| {
        file["classes"][0]["mastery_count"] = json!(4);
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::InvalidRow {
            field: "mastery_count",
            ..
        }
    ));
}

#[test]
fn a_kit_file_that_is_malformed_is_refused_with_its_reason() {
    let mut texts = fixture::texts();
    texts.kits = edited(fixture::KITS, |file| {
        file["classes"][0]["kits"][0]["weapons"][0]["id"] = json!("lightsaber");
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::UnknownId { field: "weapon", id, .. } if id == "lightsaber"
    ));

    let mut texts = fixture::texts();
    texts.kits = edited(fixture::KITS, |file| {
        file["classes"][1]["kits"][0]["armor"] = json!("plate");
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::UnknownId { field: "armor", .. }
    ));

    let mut texts = fixture::texts();
    texts.kits = edited(fixture::KITS, |file| {
        file["classes"][0]["kits"] = json!([]);
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::InvalidRow { field: "kits", .. }
    ));

    let mut texts = fixture::texts();
    texts.kits = edited(fixture::KITS, |file| {
        file["classes"][0]["kits"][0]["gear"][0] = json!({"count": 1});
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::InvalidRow { field: "gear", .. }
    ));

    let mut texts = fixture::texts();
    texts.kits = edited(fixture::KITS, |file| {
        file["classes"].as_array_mut().unwrap().remove(0);
    });
    assert_eq!(
        hero_error(&texts),
        HeroContentError::MissingRow {
            file: HeroFile::Kits,
            row: "barbarian".to_owned()
        }
    );
}

#[test]
fn a_background_file_that_is_malformed_is_refused_with_its_reason() {
    let mut texts = fixture::texts();
    texts.backgrounds = edited(fixture::BACKGROUNDS, |file| {
        file["backgrounds"][0]["feat"] = json!("lucky");
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::UnknownId { field: "feat", .. }
    ));

    let mut texts = fixture::texts();
    texts.backgrounds = edited(fixture::BACKGROUNDS, |file| {
        file["backgrounds"][0]["id"] = json!("pirate");
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::UnknownId {
            field: "background",
            ..
        }
    ));

    let mut texts = fixture::texts();
    texts.backgrounds = edited(fixture::BACKGROUNDS, |file| {
        file["backgrounds"][0]["tool"] = json!("sword");
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::UnknownId { field: "tool", .. }
    ));

    let mut texts = fixture::texts();
    texts.backgrounds = edited(fixture::BACKGROUNDS, |file| {
        file["backgrounds"] = json!([]);
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::MissingRow {
            file: HeroFile::Backgrounds,
            ..
        }
    ));
}

#[test]
fn a_species_file_that_is_malformed_is_refused_with_its_reason() {
    let mut texts = fixture::texts();
    texts.species = edited(fixture::SPECIES, |file| {
        file["species"][2]["lineages"][0]["id"] = json!("moon-elf");
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::UnknownId { field: "lineage", id, .. } if id == "moon-elf"
    ));

    let mut texts = fixture::texts();
    texts.species = edited(fixture::SPECIES, |file| {
        file["species"][8]["cantrips"][0] = json!("magic-missile");
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::UnknownId {
            field: "cantrip",
            ..
        }
    ));

    let mut texts = fixture::texts();
    texts.species = edited(fixture::SPECIES, |file| {
        file["species"].as_array_mut().unwrap().pop();
    });
    assert_eq!(
        hero_error(&texts),
        HeroContentError::MissingRow {
            file: HeroFile::Species,
            row: "tiefling".to_owned()
        }
    );

    let mut texts = fixture::texts();
    texts.species = edited(fixture::SPECIES, |file| {
        let lineage = file["species"][2]["lineages"][0].clone();
        file["species"][2]["lineages"]
            .as_array_mut()
            .unwrap()
            .push(lineage);
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::DuplicateRow {
            file: HeroFile::Species,
            ..
        }
    ));
}

#[test]
fn a_spell_file_that_is_malformed_is_refused_through_the_ruleset() {
    let mut texts = fixture::texts();
    texts.spells = "[]".to_owned();
    assert!(matches!(refused(&texts), SrdContentError::Spells(_)));
}

fn with_class_field(id: &str, edit: impl FnOnce(&mut Value)) -> SrdTexts {
    let mut texts = fixture::texts();
    texts.classes = edited(fixture::CLASSES, |file| {
        let row = file["classes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|row| row["id"] == id)
            .unwrap();
        edit(row);
    });
    texts
}

#[test]
fn a_catalog_whose_counts_overrun_the_slots_the_build_has_is_refused_at_startup() {
    // The build has four cantrip slots, four prepared slots and four class skill slots: a count
    // above them would index past the slot arrays, so the file is refused instead.
    for (class, edit, field) in [
        (
            "wizard",
            (|row: &mut Value| row["casting"]["prepared"] = json!(5)) as fn(&mut Value),
            "prepared",
        ),
        (
            "sorcerer",
            |row: &mut Value| row["casting"]["cantrips"] = json!(5),
            "cantrips",
        ),
        (
            "cleric",
            |row: &mut Value| row["casting"]["cantrips"] = json!(4),
            "cantrips",
        ),
        (
            "rogue",
            |row: &mut Value| row["skill_count"] = json!(5),
            "skill_count",
        ),
        (
            "fighter",
            |row: &mut Value| row["mastery_count"] = json!(4),
            "mastery_count",
        ),
    ] {
        let texts = with_class_field(class, edit);
        assert!(
            matches!(
                hero_error(&texts),
                HeroContentError::InvalidRow { field: found, .. } if found == field
            ),
            "{class} {field}"
        );
    }
}

#[test]
fn the_manifest_keeps_its_identity_and_a_changed_file_reads_as_a_changed_catalog() {
    let manifest = fixture::manifest();
    let identity = manifest.identity();
    assert_eq!(identity.content, "srd-manifest");
    assert!(identity.source.contains("SRD 5.2.1"));
    assert_eq!(identity.revision, 1);
    let same = Ruleset::from_texts(&manifest, &fixture::texts()).unwrap();
    assert_eq!(same.identity(), crate::srd::ruleset().identity());
    // A kit's gold edited without a revision bump: the digest tells the catalog changed.
    let mut changed = fixture::texts();
    changed.kits = edited(fixture::KITS, |file| {
        file["classes"][0]["kits"][0]["gold_gp"] = json!(16);
    });
    // Under the pinned manifest the altered file is refused (the digest it pins is not its own).
    assert!(matches!(
        Ruleset::from_texts(&manifest, &changed),
        Err(SrdContentError::DigestMismatch { .. })
    ));
    // Re-pinned, it is another catalog: the identity differs.
    let other = Ruleset::from_texts(&pinned_to(&changed), &changed).unwrap();
    assert_ne!(other.identity().digest, same.identity().digest);
    // A bumped revision is a changed catalog too.
    let bumped = Manifest::parse(&edited(MANIFEST, |file| file["revision"] = json!(2))).unwrap();
    assert_eq!(bumped.identity().revision, 2);
}

#[test]
fn a_kit_is_known_by_its_id_so_reordering_its_file_rows_changes_nothing() {
    let mut reordered = fixture::texts();
    reordered.kits = edited(fixture::KITS, |file| {
        let fighter = file["classes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|row| row["class_id"] == "fighter")
            .unwrap();
        fighter["kits"].as_array_mut().unwrap().swap(0, 1);
    });
    let rules = Ruleset::from_texts(&pinned_to(&reordered), &reordered).unwrap();
    let kits = rules.hero().class(HeroClass::Fighter).kits;
    assert_eq!(kits[0].id, "b");
    assert_eq!(kits[1].id, "a");
}

#[test]
fn a_catalog_with_gold_beyond_any_choice_is_refused_so_sums_never_overflow() {
    let mut texts = fixture::texts();
    texts.kits = edited(fixture::KITS, |file| {
        file["classes"][0]["kits"][0]["gold_gp"] = json!(4_000_000_000_u64);
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::InvalidRow {
            field: "gold_gp",
            ..
        }
    ));
    let mut texts = fixture::texts();
    texts.backgrounds = edited(fixture::BACKGROUNDS, |file| {
        file["gold_choice_b_gp"] = json!(4_000_000_000_u64);
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::InvalidRow {
            field: "gold_gp",
            ..
        }
    ));
}

#[test]
fn the_catalog_identity_names_its_source_so_a_source_only_change_reads_as_changed() {
    let manifest = fixture::manifest();
    let before = Ruleset::from_texts(&manifest, &fixture::texts()).unwrap();
    let moved = Manifest::parse(&edited(MANIFEST, |file| {
        file["source"] = json!("SRD 5.2.1 (CC-BY-4.0): another file");
    }))
    .unwrap();
    let after = Ruleset::from_texts(&moved, &fixture::texts()).unwrap();
    assert_ne!(before.identity().to_string(), after.identity().to_string());
    assert!(before.identity().to_string().contains("SRD 5.2.1"));
}

#[test]
fn a_catalog_that_cannot_make_a_complete_build_is_refused_at_startup() {
    // Fewer than six level 1 Wizard spells: creation still asks for six distinct spellbook spells.
    let mut texts = fixture::texts();
    texts.spells = edited(fixture::SPELLS, |file| {
        let mut kept = 0;
        for spell in file["spells"].as_array_mut().unwrap() {
            let wizard = spell["classes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|class| class == "wizard");
            if spell["level"] == 1 && wizard {
                kept += 1;
                if kept > 5 {
                    spell["classes"] = json!(["sorcerer"]);
                }
            }
        }
    });
    let error = refused(&texts);
    assert!(
        matches!(&error, SrdContentError::Incomplete { what } if what.contains("wizard")),
        "{error}"
    );
    // An offered Elf lineage with no row would silently lose its grants.
    let mut texts = fixture::texts();
    texts.species = edited(fixture::SPECIES, |file| {
        let elf = file["species"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|row| row["id"] == "elf")
            .unwrap();
        elf["lineages"].as_array_mut().unwrap().pop();
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::MissingRow {
            file: HeroFile::Species,
            ..
        }
    ));
}

#[test]
fn a_content_file_naming_another_edition_than_the_manifest_is_refused() {
    let mut texts = fixture::texts();
    texts.kits = edited(fixture::KITS, |file| {
        file["source"] = json!("SRD 5.1 (OGL): another edition");
    });
    assert!(matches!(
        refused(&texts),
        SrdContentError::SourceMismatch {
            kind: ContentKind::Kits,
            ..
        }
    ));
}

#[test]
fn a_class_file_that_drops_a_casters_casting_row_is_refused() {
    let texts = with_class_field("wizard", |row| row["casting"] = Value::Null);
    let error = refused(&texts);
    assert!(
        matches!(&error, SrdContentError::Incomplete { what } if what.contains("wizard")),
        "{error}"
    );
}

#[test]
fn a_manifest_with_no_source_and_an_edition_that_only_begins_alike_are_refused() {
    let empty = Manifest::parse(&edited(MANIFEST, |file| file["source"] = json!("  ")));
    assert!(matches!(
        empty,
        Err(SrdContentError::ManifestUnreadable { .. })
    ));
    // A file whose edition only begins like the manifest's (`SRD 5.2.10`) is another edition.
    let mut texts = fixture::texts();
    texts.kits = edited(fixture::KITS, |file| {
        file["source"] = json!("SRD 5.2.10 (CC-BY-4.0): another edition");
    });
    assert!(matches!(
        refused(&texts),
        SrdContentError::SourceMismatch { .. }
    ));
}

#[test]
fn a_catalog_of_another_edition_or_one_missing_a_granted_spell_is_refused_even_when_it_agrees_with_itself()
 {
    // Manifest and files all name another edition: they agree, but these rules are 5.2.1's.
    let other = edited(MANIFEST, |file| {
        file["source"] = json!("SRD 5.3 (CC-BY-4.0): later")
    });
    let manifest = Manifest::parse(&other).unwrap();
    let error = Ruleset::from_texts(&manifest, &fixture::texts()).unwrap_err();
    assert!(
        matches!(error, SrdContentError::UnsupportedEdition { .. }),
        "{error}"
    );
    // Armor of Shadows grants Mage Armor: a spell file without it would silently drop the grant.
    let mut texts = fixture::texts();
    texts.spells = edited(fixture::SPELLS, |file| {
        file["spells"]
            .as_array_mut()
            .unwrap()
            .retain(|spell| spell["id"] != "mage-armor");
    });
    let error = refused(&texts);
    assert!(
        matches!(&error, SrdContentError::Incomplete { what } if what.contains("mage-armor")),
        "{error}"
    );
}

#[test]
fn a_class_file_with_another_level_one_slot_progression_is_refused() {
    // A Wizard with three level 1 slots is not SRD 5.2.1's: the supply checks would still pass.
    let texts = with_class_field("wizard", |row| row["casting"]["slot_count"] = json!(3));
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::InvalidRow { field: "slots", .. }
    ));
    let texts = with_class_field("warlock", |row| row["casting"]["slot_count"] = json!(2));
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::InvalidRow { field: "slots", .. }
    ));
}

#[test]
fn altered_rules_cannot_load_as_the_pinned_catalog_whatever_the_file_claims_about_itself() {
    // A Wizard with one short-rest slot, claiming Pact Magic for itself: the slot table is the
    // SRD's, not the file's.
    let texts = with_class_field("wizard", |row| {
        row["casting"]["pact"] = json!(true);
        row["casting"]["slot_count"] = json!(1);
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::InvalidRow { field: "slots", .. }
    ));
    // A Warlock with two non-Pact slots.
    let texts = with_class_field("warlock", |row| {
        row["casting"]["pact"] = json!(false);
        row["casting"]["slot_count"] = json!(2);
    });
    assert!(matches!(
        hero_error(&texts),
        HeroContentError::InvalidRow { field: "slots", .. }
    ));
    // Any edit of a file that still reads is caught by the pinned digest.
    let mut texts = fixture::texts();
    texts.backgrounds = edited(fixture::BACKGROUNDS, |file| {
        file["gold_choice_b_gp"] = json!(51);
    });
    assert!(matches!(
        refused(&texts),
        SrdContentError::DigestMismatch { .. }
    ));
}
