use std::path::PathBuf;

use df_battlefield::audio::{Bus, Category};
use df_battlefield::wire::{AUDIO_MANIFEST_FILE, AudioLogEntry, AudioMix, AudioVerb};

use crate::audio::{MixSaveError, file_path, log_line, read_manifest, with_mix};

/// The battle assets folder.
fn assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle")
}

#[test]
fn a_single_relative_asset_folder_has_a_resolvable_shared_audio_root() {
    use crate::audio::shared_root;
    use std::path::Path;
    assert_eq!(
        shared_root(Path::new("battle")).canonicalize().unwrap(),
        std::env::current_dir().unwrap().canonicalize().unwrap()
    );
    assert_eq!(shared_root(Path::new("assets/battle")), Path::new("assets"));
    let dir = assets();
    assert_eq!(shared_root(&dir), dir.parent().unwrap());
}

#[test]
fn the_shipped_library_is_whole_and_every_listed_file_exists() {
    let assets = assets();
    let manifest = read_manifest(&assets).expect("the sound manifest is readable and whole");
    let mut files = 0;
    for file in manifest.files() {
        let path = file_path(&assets, &manifest, file).expect("a listed file resolves");
        assert!(path.is_file(), "{file} is missing at {}", path.display());
        files += 1;
    }
    assert!(files > 100, "the library lists {files} files");
    for set in ["church", "barn", "barn_rain"] {
        let ambience = &manifest.ambience[set];
        assert!(
            !ambience.beds.is_empty() && !ambience.one_shots.is_empty(),
            "{set}"
        );
        for bed in &ambience.beds {
            assert_eq!(manifest.sounds[&bed.sound].category, Category::AmbienceBed);
        }
    }
}

#[test]
fn the_scenes_name_ambience_sets_the_library_has() {
    let manifest = read_manifest(&assets()).expect("the sound manifest is readable");
    for scene in ["church", "barn"] {
        let text = std::fs::read_to_string(assets().join(format!("scenes/{scene}.json")))
            .expect("the scene manifest is readable");
        let value: serde_json::Value = serde_json::from_str(&text).expect("scene JSON");
        let set = value
            .pointer("/resources/battle/audio/ambience")
            .and_then(serde_json::Value::as_str)
            .expect("the scene names its ambience");
        assert!(manifest.ambience.contains_key(set), "{scene} names {set}");
    }
}

#[test]
fn only_the_manifest_and_its_listed_files_are_served() {
    let assets = assets();
    let manifest = read_manifest(&assets).expect("the sound manifest is readable");
    assert!(file_path(&assets, &manifest, AUDIO_MANIFEST_FILE).is_some());
    assert!(file_path(&assets, &manifest, "ui/hit.mp3").is_some());
    for refused in [
        "ui/../../../Cargo.toml",
        "battle/../manifest.json",
        "ui/not-listed.mp3",
        "nowhere/hit.mp3",
        "source-manifest.json",
        "battle/source-manifest.json",
    ] {
        assert_eq!(file_path(&assets, &manifest, refused), None, "{refused}");
    }
}

#[test]
fn a_log_line_says_how_late_a_sound_is_heard_after_its_visual() {
    let entry = AudioLogEntry {
        verb: AudioVerb::Play,
        sound: "blade_hit".to_owned(),
        seq: Some(12),
        cause: "strike".to_owned(),
        at_ms: 1_034.4,
        visual_ms: Some(1_010.0),
        duration_ms: 480.0,
        pan: -0.25,
        bus: Some(Bus::Sfx),
        gain_db: Some(-8.54),
    };
    assert_eq!(
        log_line("34eb266d", &entry),
        "BATTLE audio play level=34eb266d sound=blade_hit seq=12 cause=strike at_ms=1034 \
         visual_ms=1010 offset_ms=24 duration_ms=480 pan=-0.25 bus=sfx gain_db=-8.5"
    );
    let ambience = AudioLogEntry {
        verb: AudioVerb::Drop,
        sound: "church lark".to_owned(),
        seq: None,
        cause: "bus_full".to_owned(),
        visual_ms: None,
        bus: None,
        gain_db: None,
        ..entry
    };
    assert_eq!(
        log_line("l", &ambience),
        "BATTLE audio drop level=l sound=church_lark seq=none cause=bus_full at_ms=1034 \
         visual_ms=none offset_ms=none duration_ms=480 pan=-0.25 bus=none gain_db=none"
    );
}

const NEWLINE: char = '\n';

/// A scene manifest as people write them: inline arrays, an audio block without a mix.
const SCENE: &str = r#"{
  "resources": {
    "battle": {
      "scene_id": "church",
      "grid": {
        "centre_m": [-4.0, 11.5]
      },
      "audio": {
        "ambience": "church"
      },
      "post": {
        "lift": [0.0, 0.0, 0.002]
      }
    }
  }
}
"#;

#[test]
fn a_saved_mix_changes_only_the_scene_audio_block() {
    let mix = AudioMix {
        ambience: -12.5,
        ..AudioMix::default()
    };
    let edited = with_mix(SCENE, &mix).expect("the mix goes in");
    let read: serde_json::Value = serde_json::from_str(&edited).expect("still JSON");
    let saved: AudioMix = serde_json::from_value(
        read.pointer("/resources/battle/audio/mix")
            .cloned()
            .unwrap(),
    )
    .expect("the mix reads back");
    assert_eq!(saved, mix);
    let (old, new): (Vec<&str>, Vec<&str>) = (SCENE.lines().collect(), edited.lines().collect());
    let same_start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let same_end = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    assert_eq!(
        same_start + same_end + 1,
        old.len(),
        "only the ambience line (now followed by the mix) changes; inline arrays stay"
    );
    assert_eq!(new.len(), old.len() + 8, "the mix adds its eight lines");
    let again = with_mix(&edited, &AudioMix::default()).expect("a second save replaces it");
    assert_eq!(again.lines().count(), edited.lines().count());
    assert!(again.ends_with(NEWLINE));
    let shipped = std::fs::read_to_string(assets().join("scenes/church.json"))
        .expect("the church scene is readable");
    with_mix(&shipped, &mix).expect("the shipped church scene takes a mix");
}

#[test]
fn a_mix_out_of_range_or_a_manifest_without_audio_is_refused() {
    let loud = AudioMix {
        sfx: 20.0,
        ..AudioMix::default()
    };
    assert_eq!(with_mix("{}", &loud), Err(MixSaveError::Invalid));
    let bare = r#"{ "resources": { "battle": {} } }"#;
    assert_eq!(
        with_mix(bare, &AudioMix::default()),
        Err(MixSaveError::NoAudioBlock)
    );
}
