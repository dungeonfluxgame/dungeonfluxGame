use std::path::Path;

use crate::scene::scene_for;

fn write(directory: &Path, file: &str, text: &str) {
    let path = directory.join(file);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("folder");
    std::fs::write(path, text).expect("written");
}

#[test]
fn the_manifest_naming_a_level_gives_its_scene_and_look() {
    let assets = tempfile::tempdir().expect("temporary folder");
    write(
        assets.path(),
        "scenes/barn.json",
        r#"{ "version": 1, "resources": { "battle": { "scene_id": "barn", "level_id": "58d333ae",
            "cutaway": { "clip_height_m": 2.0, "margin_m": 1.5 },
            "post": { "tilt_shift": { "enabled": true, "centre": 0.5, "blur_px": 10 } },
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
        tilt.saturation, 1.2,
        "a setting the manifest leaves out takes its default"
    );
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
