use std::path::PathBuf;

use df_battlefield::vfx::{DEFAULT_FAMILY, Form, MAX_FAMILIES, ManifestError, Model, VfxManifest};
use df_battlefield::wire::{CreatureSize, CueKind, CueView, VfxLogEntry, VfxPhase};

use crate::vfx::{library_files, log_line, read_manifest};

/// The battle assets folder.
fn assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle")
}

/// The library the page loads.
fn manifest() -> VfxManifest {
    read_manifest(&assets()).expect("the effect manifest is readable and whole")
}

fn cue(kind: CueKind) -> CueView {
    CueView {
        kind,
        spell: None,
        attack: None,
        damage_type: None,
        condition: None,
        from: None,
        to: None,
        thrown: false,
        heavy: false,
        feature: None,
    }
}

fn spell(kind: CueKind, id: &str, damage_type: Option<&str>) -> CueView {
    CueView {
        spell: Some(id.to_owned()),
        damage_type: damage_type.map(str::to_owned),
        ..cue(kind)
    }
}

fn attack(id: &str, damage_type: &str) -> CueView {
    CueView {
        attack: Some(id.to_owned()),
        damage_type: Some(damage_type.to_owned()),
        ..cue(CueKind::Ranged)
    }
}

#[test]
fn the_manifest_names_every_form_and_fits_the_shader_table() {
    let manifest = manifest();
    assert!(manifest.family_order().len() <= MAX_FAMILIES);
    for key in manifest.forms.keys() {
        assert!(
            Form::ALL.iter().any(|form| form.key() == key),
            "forms.{key} is no form"
        );
    }
    for kind in CueKind::ALL {
        assert!(
            manifest.kind_forms.contains_key(kind.key()),
            "no form for kind {}",
            kind.key()
        );
    }
}

#[test]
fn a_spell_named_in_the_manifest_takes_its_own_form_and_its_damage_family() {
    let manifest = manifest();
    let fire_bolt = manifest.look(&spell(CueKind::Ranged, "fire_bolt", Some("fire")), None);
    assert_eq!(fire_bolt.recipe, "spell:fire_bolt/bolt/fire");
    let blast = manifest.look(
        &spell(CueKind::Ranged, "eldritch_blast", Some("force")),
        None,
    );
    assert_eq!((blast.form, blast.family.as_str()), (Form::Beam, "force"));
    let frost = manifest.look(&spell(CueKind::Ranged, "ray_of_frost", Some("cold")), None);
    assert_eq!((frost.form, frost.family.as_str()), (Form::Beam, "frost"));
    let missile = manifest.look(
        &spell(CueKind::Target, "magic_missile", Some("force")),
        None,
    );
    assert_eq!(missile.form, Form::Darts);
    assert_eq!(missile.timing.count, 3);
    let heal = manifest.look(&spell(CueKind::Target, "cure_wounds", None), None);
    assert_eq!(heal.recipe, "spell:cure_wounds/rise/healing");
}

#[test]
fn an_area_takes_its_shape_and_a_spell_without_an_entry_falls_back_to_its_damage() {
    let manifest = manifest();
    let cone = manifest.look(
        &spell(CueKind::Area, "a_new_spell", Some("cold")),
        Some("cone"),
    );
    assert_eq!(cone.recipe, "spell:a_new_spell/cone/frost");
    let fireball = manifest.look(
        &spell(CueKind::Area, "fireball", Some("fire")),
        Some("sphere"),
    );
    assert_eq!(
        (fireball.form, fireball.family.as_str()),
        (Form::Burst, "fire")
    );
    let wall = manifest.look(
        &spell(CueKind::Area, "wall_of_fire", Some("fire")),
        Some("line"),
    );
    assert_eq!(wall.form, Form::Wall);
    let breath = CueView {
        attack: Some("fire_breath".to_owned()),
        damage_type: Some("fire".to_owned()),
        ..cue(CueKind::Area)
    };
    assert_eq!(
        manifest.look(&breath, Some("cone")).recipe,
        "attack:fire_breath/breath/fire"
    );
}

#[test]
fn a_weapon_flies_as_its_model_and_a_magical_shot_as_a_bolt_of_its_damage() {
    let manifest = manifest();
    let arrow = manifest.look(&attack("longbow", "piercing"), None);
    assert_eq!(
        (arrow.form, arrow.model),
        (Form::Missile, Some(Model::Arrow))
    );
    assert_eq!(arrow.family, "steel");
    let axe = manifest.look(&attack("handaxe", "slashing"), None);
    assert_eq!(axe.model, Some(Model::Handaxe));
    let unknown = manifest.look(&attack("thrown_rock_of_a_new_monster", "bludgeoning"), None);
    assert_eq!(
        (unknown.form, unknown.model),
        (Form::Missile, Some(manifest.default_model))
    );
    let fiery = manifest.look(&attack("fiery_bolt", "fire"), None);
    assert_eq!(fiery.recipe, "attack:fiery_bolt/bolt/fire");
    assert_eq!(fiery.model, None);
    let ray = manifest.look(&attack("necrotic_ray", "necrotic"), None);
    assert_eq!((ray.form, ray.family.as_str()), (Form::Beam, "necrotic"));
    let blow = CueView {
        attack: Some("longsword".to_owned()),
        damage_type: Some("slashing".to_owned()),
        ..cue(CueKind::Melee)
    };
    assert_eq!(
        manifest.look(&blow, None).recipe,
        "attack:longsword/slash/steel"
    );
}

#[test]
fn a_cue_with_nothing_named_falls_back_to_its_kind_and_a_condition_to_its_family() {
    let manifest = manifest();
    let frightened = CueView {
        condition: Some("frightened".to_owned()),
        ..cue(CueKind::Condition)
    };
    assert_eq!(
        manifest.look(&frightened, None).recipe,
        "kind:condition/mark/necrotic"
    );
    assert_eq!(
        manifest.look(&cue(CueKind::Teleport), None).recipe,
        "kind:teleport/teleport/arcane"
    );
    assert_eq!(
        manifest.look(&cue(CueKind::Summon), None).form,
        Form::Summon
    );
}

#[test]
fn a_manifest_naming_a_family_it_lacks_is_refused() {
    let mut manifest = manifest();
    manifest
        .damage_families
        .insert("cold".to_owned(), "snow".to_owned());
    assert_eq!(
        manifest.validate(),
        Err(ManifestError::UnknownFamily {
            at: "damage type cold".to_owned(),
            family: "snow".to_owned(),
        })
    );
    let mut manifest = self::manifest();
    manifest.families.remove(DEFAULT_FAMILY);
    assert!(matches!(
        manifest.validate(),
        Err(ManifestError::Families(_))
    ));
}

#[test]
fn every_figure_finds_art_by_its_id_its_kind_or_its_size() {
    let manifest = manifest();
    let sprites = &manifest.sprites;
    assert_eq!(
        sprites.art_for("hero-4", "cleric", CreatureSize::Medium),
        Some("wren")
    );
    assert_eq!(
        sprites.art_for("goblin_2", "bandit", CreatureSize::Medium),
        Some("bandit")
    );
    assert_eq!(
        sprites.art_for("wolf_1", "wolf", CreatureSize::Medium),
        Some("silhouette-beast")
    );
    assert_eq!(
        sprites.art_for("hero-5", "cleric", CreatureSize::Medium),
        Some("silhouette-biped")
    );
    assert_eq!(
        sprites.art_for("goblin_1", "goblin", CreatureSize::Small),
        Some("goblin")
    );
    assert_eq!(
        sprites.art_for("ogre_1", "ogre", CreatureSize::Large),
        Some("ogre")
    );
    let missing = sprites.missing_art();
    assert!(missing.contains(&"tamsin".to_owned()) && !missing.contains(&"goblin".to_owned()));
    for art in sprites.art.values() {
        assert!(
            assets().join("vfx").join(&art.file).is_file(),
            "{} is missing",
            art.file
        );
    }
}

/// One spell of the rules' data: its id, its first damage type, its area's shape and its attack.
struct DataSpell {
    id: String,
    damage_type: Option<String>,
    shape: Option<String>,
    attack: Option<String>,
}

/// The value of the first `key = "value"` in `text`.
fn quoted(text: &str, key: &str) -> Option<String> {
    let needle = format!("{key} = \"");
    let start = text.find(&needle)? + needle.len();
    let end = text[start..].find('"')?;
    Some(text[start..start + end].to_owned())
}

/// Every spell in `assets/battle/data/spells/*.lua`: each is a line `    <id> = { name = ` and
/// what follows up to the next.
fn data_spells() -> Vec<DataSpell> {
    let directory = assets().join("data/spells");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&directory)
        .expect("the spell data is readable")
        .map(|entry| entry.expect("a spell file").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "lua"))
        .collect();
    files.sort();
    let mut spells = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).expect("a spell file is readable");
        let mut starts: Vec<(usize, String)> = Vec::new();
        let mut at = 0;
        for line in text.split_inclusive('\n') {
            if let Some(rest) = line.strip_prefix("    ")
                && let Some((id, _)) = rest.split_once(" = { name = ")
                && id.chars().all(|character| {
                    character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_'
                })
            {
                starts.push((at, id.to_owned()));
            }
            at += line.len();
        }
        for (index, (start, id)) in starts.iter().enumerate() {
            let end = starts.get(index + 1).map_or(text.len(), |(next, _)| *next);
            let body = &text[*start..end];
            spells.push(DataSpell {
                id: id.clone(),
                damage_type: quoted(body, "type"),
                shape: quoted(body, "shape"),
                attack: quoted(body, "attack"),
            });
        }
    }
    spells
}

/// The cue a spell makes most: an attack roll for an attack spell, its area for an area spell,
/// its target otherwise.
fn cue_of(spell: &DataSpell) -> CueView {
    let kind = match (spell.attack.as_deref(), spell.shape.as_deref()) {
        (Some("melee"), _) => CueKind::Melee,
        (Some(_), _) => CueKind::Ranged,
        (None, Some(_)) => CueKind::Area,
        (None, None) => CueKind::Target,
    };
    CueView {
        spell: Some(spell.id.clone()),
        damage_type: spell.damage_type.clone(),
        ..cue(kind)
    }
}

#[test]
fn every_spell_in_the_rules_data_has_a_look() {
    let manifest = manifest();
    let spells = data_spells();
    assert!(
        spells.len() >= 200,
        "the spell data reads whole ({} spells)",
        spells.len()
    );
    for spell in &spells {
        let look = manifest.look(&cue_of(spell), spell.shape.as_deref());
        assert!(
            manifest.families.contains_key(&look.family),
            "{}: {}",
            spell.id,
            look.recipe
        );
        assert!(
            look.recipe.starts_with(&format!("spell:{}/", spell.id)),
            "{}",
            look.recipe
        );
        // A spell that deals damage and names no family of its own is shaded as its damage.
        let named = manifest
            .spells
            .get(&spell.id)
            .and_then(|entry| entry.family.as_ref());
        if let (Some(damage_type), None) = (&spell.damage_type, named) {
            assert_eq!(
                Some(&look.family),
                manifest.damage_families.get(damage_type),
                "{}",
                spell.id
            );
        }
        // Every spell that names neither a family nor a damage type is in the manifest.
        if spell.damage_type.is_none() {
            assert!(
                named.is_some(),
                "{} has no damage type and no family",
                spell.id
            );
        }
        let own_form = manifest
            .spells
            .get(&spell.id)
            .is_some_and(|entry| entry.forms.contains_key(cue_of(spell).kind.key()));
        if let (Some(shape), false) = (spell.shape.as_deref(), own_form) {
            assert_eq!(
                Some(look.form),
                Form::of_area(shape),
                "{} over a {shape}",
                spell.id
            );
        }
    }
    for id in manifest.spells.keys() {
        assert!(
            spells.iter().any(|spell| &spell.id == id),
            "the manifest names {id}, which the rules lack"
        );
    }
}

/// The rules' `.lua` files under `directory`, read, in name order.
fn lua_texts(directory: &std::path::Path) -> Vec<String> {
    let mut texts = Vec::new();
    let mut entries: Vec<PathBuf> = std::fs::read_dir(directory)
        .expect("the rules folder is readable")
        .map(|entry| entry.expect("a rules entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            texts.extend(lua_texts(&path));
        } else if path.extension().is_some_and(|extension| extension == "lua") {
            texts.push(std::fs::read_to_string(&path).expect("a rules file is readable"));
        }
    }
    texts
}

/// Each id written `<before><id><after>` in `text`, an id being lowercase letters, digits and
/// underscores.
fn ids_between(text: &str, before: &str, after: &str) -> Vec<String> {
    text.match_indices(before)
        .filter_map(|(at, _)| {
            let rest = &text[at + before.len()..];
            let (id, _) = rest.split_once(after)?;
            let plain = !id.is_empty()
                && id.chars().all(|character| {
                    character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_'
                });
            plain.then(|| id.to_owned())
        })
        .collect()
}

#[test]
fn every_spell_weapon_monster_action_and_feature_has_its_own_look() {
    let manifest = manifest();
    // Every spell names its family and a form for each cue it makes, so none falls back.
    for spell in data_spells() {
        let entry = manifest
            .spells
            .get(&spell.id)
            .unwrap_or_else(|| panic!("spell {} has no entry", spell.id));
        assert!(entry.family.is_some(), "spell {} names no family", spell.id);
        for kind in [cue_of(&spell).kind, CueKind::Target, CueKind::Caster] {
            assert!(
                entry.forms.contains_key(kind.key()),
                "spell {} has no {} form",
                spell.id,
                kind.key()
            );
        }
    }
    // Every weapon and every stat block's action has its own entry with a target form.
    let weapons = std::fs::read_to_string(assets().join("data/weapons.lua"))
        .expect("the weapon data is readable");
    let weapon_ids = ids_between(&weapons, "\n    ", " = weapon(");
    assert!(weapon_ids.len() >= 30, "the weapons read whole");
    let action_ids: Vec<String> = lua_texts(&assets().join("data/monsters"))
        .iter()
        .flat_map(|text| ids_between(text, "{ id = \"", "\", name = \""))
        .collect();
    assert!(action_ids.len() >= 300, "the stat blocks read whole");
    for id in weapon_ids.iter().chain(&action_ids) {
        let entry = manifest
            .attacks
            .get(id)
            .unwrap_or_else(|| panic!("attack {id} has no entry"));
        assert!(
            entry.forms.contains_key(CueKind::Target.key()),
            "attack {id} has no target form"
        );
    }
    for id in manifest.attacks.keys() {
        assert!(
            id == "unarmed_strike" || weapon_ids.contains(id) || action_ids.contains(id),
            "the manifest names attack {id}, which the rules lack"
        );
    }
    // Every feature's look is for an event the rules emit.
    let emitted: Vec<String> = lua_texts(&assets().join("rules"))
        .iter()
        .flat_map(|text| ids_between(text, "ctx, \"", "\""))
        .collect();
    assert!(!manifest.features.is_empty());
    for (id, entry) in &manifest.features {
        assert!(
            emitted.contains(id),
            "feature {id} is no event the rules emit"
        );
        assert!(
            entry.forms.contains_key(CueKind::Target.key()),
            "feature {id} has no target form"
        );
    }
}

#[test]
fn the_host_serves_only_the_manifest_and_its_pictures() {
    let manifest = manifest();
    let files = library_files(&manifest);
    assert_eq!(files[0], df_battlefield::wire::VFX_MANIFEST_FILE);
    assert_eq!(files.len(), manifest.sprites.art.len() + 1);
    assert!(files.iter().all(|file| !file.contains("..")));
}

#[test]
fn an_effect_log_line_carries_its_part_timing_and_outcome_and_nothing_else() {
    let entry = VfxLogEntry {
        seq: 41,
        recipe: "spell:fire_bolt/bolt/fire\nBATTLE forged".to_owned(),
        part: "impact".to_owned(),
        phase: VfxPhase::End,
        at_ms: 1234.4,
        duration_ms: 600.2,
        hit: Some(false),
        play_ms: None,
    };
    assert_eq!(
        log_line("barn", &entry),
        "BATTLE vfx end level=barn seq=41 recipe=spell:fire_bolt/bolt/fire_BATTLE_forged \
         part=impact at_ms=1234 duration_ms=600 hit=false"
    );
}
