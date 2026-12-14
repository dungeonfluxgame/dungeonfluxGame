use std::path::Path;

use df_battlefield::wire::{GradeSettings, PatinaSettings, TiltShiftSettings, Tonemap};

use crate::floor::GridFit;
use crate::scene::{default_level, grid_fit_for, scene_for};

fn write(directory: &Path, file: &str, text: &str) {
    let path = directory.join(file);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("folder");
    std::fs::write(path, text).expect("written");
}

#[test]
fn outdoor_status_comes_from_the_scene_not_its_name_or_cutaway() {
    let assets = tempfile::tempdir().expect("temporary folder");
    for (setting, expected) in [("true", true), ("false", false), ("null", false)] {
        write(
            assets.path(),
            "scenes/court.json",
            &format!(
                r#"{{"resources":{{"battle":{{"level_id":"12345678","scene_id":"court",
                    "outdoors":{setting}}}}}}}"#
            ),
        );
        let (scene, problems) = scene_for(assets.path(), "12345678");
        assert!(problems.is_empty());
        assert_eq!(scene.unwrap().outdoors, expected);
    }
}

#[test]
fn the_manifest_naming_a_level_gives_its_scene_and_look() {
    let assets = tempfile::tempdir().expect("temporary folder");
    write(
        assets.path(),
        "scenes/barn.json",
        r#"{ "version": 1, "resources": { "battle": { "scene_id": "barn", "level_id": "58d333ae",
            "cutaway": { "clip_height_m": 2.0, "margin_m": 1.5 },
            "post": { "tilt_shift": { "enabled": true, "centre": 0.5, "blur_px": 10 },
                "grade": { "exposure_ev": 0.5, "tonemap": "filmic", "lift": [0.0, 0.0, 0.02] },
                "patina": { "dust": 0.2, "rays": 0.6 } },
            "camera": { "follow": { "resume_s": 6.0 } } } } }"#,
    );
    write(assets.path(), "scenes/a_broken.json", "{ not json");
    write(assets.path(), "scenes/notes.txt", "ignored");
    let (scene, problems) = scene_for(assets.path(), "58d333ae");
    let scene = scene.expect("the barn scene");
    assert_eq!(scene.scene_id, "barn");
    assert_eq!(
        scene.cutaway.map(|cutaway| cutaway.clip_height_m),
        Some(2.0)
    );
    let tilt = scene.tilt_shift.expect("a tilt-shift");
    assert!(tilt.enabled);
    assert_eq!((tilt.centre, tilt.blur_px), (0.5, 10.0));
    assert_eq!(
        tilt.height,
        TiltShiftSettings::default().height,
        "a setting the manifest leaves out takes its default"
    );
    let grade = scene.grade.expect("a grade");
    assert_eq!(grade.exposure_ev, 0.5);
    assert_eq!(grade.tonemap, Tonemap::Filmic);
    assert_eq!(grade.lift, [0.0, 0.0, 0.02]);
    assert_eq!(grade.contrast, GradeSettings::default().contrast);
    let patina = scene.patina.expect("a patina");
    assert_eq!((patina.dust, patina.rays), (0.2, 0.6));
    assert_eq!(patina.grain, PatinaSettings::default().grain);
    let follow = scene.follow.expect("a camera follow");
    assert_eq!((follow.enabled, follow.resume_s), (true, 6.0));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].starts_with("scene a_broken.json:"),
        "{problems:?}"
    );
    assert_eq!(scene_for(assets.path(), "aaaaaaaa").0, None);
    assert_eq!(
        scene_for(&assets.path().join("missing"), "58d333ae"),
        (None, vec![])
    );
}

#[test]
fn the_manifest_naming_a_level_gives_its_grid_fit_and_the_default_level() {
    let assets = tempfile::tempdir().expect("temporary folder");
    write(
        assets.path(),
        "scenes/barn.json",
        r#"{ "resources": { "battle": { "scene_id": "barn", "level_id": "58d333ae" } } }"#,
    );
    write(
        assets.path(),
        "scenes/church.json",
        r#"{ "resources": { "battle": { "scene_id": "church", "level_id": "34eb266d",
            "default": true, "grid": { "cols": 18, "rows": 22, "centre_m": [-4.0, 12.5] } } } }"#,
    );
    write(
        assets.path(),
        "scenes/odd.json",
        r#"{ "resources": { "battle": { "scene_id": "odd", "level_id": "aaaaaaaa",
            "grid": { "size": 3 } } } }"#,
    );
    let (fit, problems) = grid_fit_for(assets.path(), "34eb266d");
    assert_eq!(
        fit,
        GridFit {
            cols: Some(18),
            rows: Some(22),
            centre_m: Some([-4.0, 12.5]),
        }
    );
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        grid_fit_for(assets.path(), "58d333ae").0,
        GridFit::default()
    );
    let (fit, problems) = grid_fit_for(assets.path(), "aaaaaaaa");
    assert_eq!(
        fit,
        GridFit::default(),
        "an unreadable grid takes the default"
    );
    assert!(
        problems[0].starts_with("scene odd.json: grid:"),
        "{problems:?}"
    );
    assert_eq!(default_level(assets.path()).as_deref(), Some("34eb266d"));
    assert_eq!(default_level(&assets.path().join("missing")), None);
}

#[test]
fn manifest_cache_reuses_unchanged_files_and_reloads_when_modified() {
    let assets = tempfile::tempdir().expect("temporary folder");
    write(
        assets.path(),
        "scenes/keep.json",
        r#"{ "resources": { "battle": { "scene_id": "keep_v1", "level_id": "11223344" } } }"#,
    );
    let (first, problems) = scene_for(assets.path(), "11223344");
    assert!(problems.is_empty());
    assert_eq!(first.expect("v1 scene").scene_id, "keep_v1");

    // Second read hits cache identically.
    let (second, problems) = scene_for(assets.path(), "11223344");
    assert!(problems.is_empty());
    assert_eq!(second.expect("cached scene").scene_id, "keep_v1");

    // Modifying the manifest (changed len/mtime) invalidates the cache entry immediately.
    write(
        assets.path(),
        "scenes/keep.json",
        concat!(
            r#"{ "resources": { "battle": { "#,
            r#""scene_id": "keep_v2_reloaded", "level_id": "11223344" } } }"#,
        ),
    );
    let (third, problems) = scene_for(assets.path(), "11223344");
    assert!(problems.is_empty());
    assert_eq!(third.expect("v2 scene").scene_id, "keep_v2_reloaded");
}
