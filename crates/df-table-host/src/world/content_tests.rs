use serde_json::json;

use super::content::{ContentError, check};
use super::document::{WorldDelta, WorldDocument, WorldState};
use crate::playground::PlaygroundFiles;

fn world_at(place: Option<&str>) -> WorldDocument {
    let mut world = WorldDocument::default();
    let state = WorldState {
        place: place.map(str::to_owned),
        ..WorldState::default()
    };
    world
        .apply(&WorldDelta::place(WorldState::default(), state))
        .expect("placed");
    world
}

fn assets_with(manifest: Option<&str>, bible: Option<serde_json::Value>) -> tempfile::TempDir {
    let assets = tempfile::tempdir().expect("assets");
    if let Some(manifest) = manifest {
        std::fs::write(assets.path().join("content.json"), manifest).unwrap();
    }
    if let Some(bible) = bible {
        std::fs::create_dir_all(assets.path().join("world")).unwrap();
        std::fs::write(assets.path().join("world/bible.json"), bible.to_string()).unwrap();
    }
    assets
}

fn files(assets: &tempfile::TempDir) -> PlaygroundFiles {
    PlaygroundFiles::new(assets.path().to_path_buf(), "pkg".into())
}

const MANIFEST: &str = r#"{"world_bible": "world/bible.json"}"#;

fn bible_with_market() -> serde_json::Value {
    json!({"items": [], "places": [{"id": "market", "name": "Market", "description": "Stalls.",
        "stalls": []}], "voice_packs": []})
}

#[test]
fn a_saved_world_at_a_bible_place_needs_the_content_that_supplies_it() {
    let at_market = world_at(Some("market"));

    // No manifest: the bible is empty and cannot supply the place.
    assert_eq!(
        check(&files(&assets_with(None, None)), &at_market),
        Err(ContentError::ManifestMissing)
    );
    // A manifest that names a bible that is not there.
    assert_eq!(
        check(&files(&assets_with(Some(MANIFEST), None)), &at_market),
        Err(ContentError::BibleMissing)
    );
    // A bible without the place, and one that is not a bible.
    let other = json!({"items": [], "places": [], "voice_packs": []});
    assert_eq!(
        check(
            &files(&assets_with(Some(MANIFEST), Some(other))),
            &at_market
        ),
        Err(ContentError::PlaceMissing {
            place: "market".to_owned()
        })
    );
    let broken = assets_with(Some(MANIFEST), Some(json!({"items": 7})));
    assert_eq!(
        check(&files(&broken), &at_market),
        Err(ContentError::BibleInvalid)
    );
    // A manifest that is not one.
    assert!(matches!(
        check(&files(&assets_with(Some("{ nope"), None)), &at_market),
        Err(ContentError::ManifestInvalid { .. })
    ));
    // The content that supplies it.
    let whole = assets_with(Some(MANIFEST), Some(bible_with_market()));
    assert_eq!(check(&files(&whole), &at_market), Ok(()));
}

#[test]
fn a_world_with_no_place_state_stands_on_an_empty_bible() {
    assert_eq!(
        check(&files(&assets_with(None, None)), &WorldDocument::default()),
        Ok(())
    );
}

#[test]
fn a_world_at_a_designed_place_needs_a_bible_too() {
    use df_content::world_bible::Place;
    let mut world = WorldDocument::default();
    let state = WorldState {
        designed: Some(Place {
            id: "stall-yard".to_owned(),
            name: "Stall yard".to_owned(),
            description: String::new(),
            stalls: Vec::new(),
            things: Vec::new(),
        }),
        ..WorldState::default()
    };
    world
        .apply(&WorldDelta::place(WorldState::default(), state))
        .expect("placed");

    // Its items and prices are the bible's: with no manifest, or a manifest whose bible is gone, it
    // does not start.
    assert_eq!(
        check(&files(&assets_with(None, None)), &world),
        Err(ContentError::ManifestMissing)
    );
    assert_eq!(
        check(&files(&assets_with(Some(MANIFEST), None)), &world),
        Err(ContentError::BibleMissing)
    );
    let whole = assets_with(Some(MANIFEST), Some(bible_with_market()));
    assert_eq!(check(&files(&whole), &world), Ok(()));
}
