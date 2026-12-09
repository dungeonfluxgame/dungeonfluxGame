use std::path::Path;

use serde_json::json;

use df_battlefield::wire::LevelFormat;

use crate::catalog::{CatalogError, FileError, LevelCatalog, SkipCause};
use crate::level::LevelError;

fn write(directory: &Path, file: &str, text: &str) {
    let path = directory.join(file);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("folder");
    std::fs::write(path, text).expect("written");
}

/// A version 2 SOG `meta.json` with `count` splats whose centres span 0..10 m on each axis.
fn single_meta(count: u32) -> String {
    let ten = 11.0_f32.ln(); // unlog(ln 11) = 10
    let codebook: Vec<f32> = (0..256).map(|index| index as f32 / 256.0).collect();
    json!({
        "version": 2,
        "count": count,
        "means": {"mins": [0.0, 0.0, 0.0], "maxs": [ten, ten, ten]},
        "scales": {"codebook": codebook},
        "sh0": {"codebook": codebook},
    })
    .to_string()
}

fn streamed_meta() -> String {
    json!({
        "version": 1,
        "counts": [100, 50],
        "lodLevels": 2,
        "filenames": ["0_0/meta.json", "1_0/meta.json"],
        "tree": {"bound": {"min": [-1.0, -1.0, -1.0], "max": [3.0, 3.0, 3.0]},
                 "lods": {"0": {"file": 0, "offset": 0, "count": 100},
                          "1": {"file": 1, "offset": 0, "count": 50}}},
    })
    .to_string()
}

/// A levels folder: two served levels (no voxels) and six refused catalog entries.
pub(crate) fn catalog_directory() -> tempfile::TempDir {
    let directory = tempfile::tempdir().expect("temporary folder");
    let root = directory.path();
    write(
        root,
        "catalog.json",
        &json!({"version": 1, "levels": [
            {"id": "aaaaaaaa", "name": "Barn", "creator": "someone", "format": "single_sog"},
            {"id": "bbbbbbbb", "name": "Town", "format": "streamed_sog", "rotate_z_180": false},
            {"id": "BAD", "name": "Bad id", "format": "single_sog"},
            {"id": "aaaaaaaa", "name": "Repeat", "format": "single_sog"},
            {"id": "cccccccc", "name": "Mesh", "format": "ply"},
            {"id": "dddddddd", "name": "Missing", "format": "single_sog"},
            {"id": "eeeeeeee", "name": "Old", "format": "single_sog"},
            {"id": "ffffffff", "name": "Empty", "format": "single_sog"},
        ]})
        .to_string(),
    );
    write(root, "aaaaaaaa/meta.json", &single_meta(10));
    write(root, "aaaaaaaa/means_l.webp", "bytes");
    write(root, "bbbbbbbb/lod-meta.json", &streamed_meta());
    write(root, "eeeeeeee/meta.json", r#"{"version": 1}"#);
    write(root, "ffffffff/meta.json", &single_meta(0));
    directory
}

#[test]
fn served_levels_carry_their_manifest_facts_in_world_space() {
    let directory = catalog_directory();
    let catalog = LevelCatalog::load(directory.path()).expect("a catalog");
    let ids: Vec<&str> = catalog
        .levels()
        .iter()
        .map(|level| level.entry.id.as_str())
        .collect();
    assert_eq!(ids, ["aaaaaaaa", "bbbbbbbb"]);

    let barn = catalog.level("aaaaaaaa").expect("served");
    assert_eq!(barn.entry.format, LevelFormat::SingleSog);
    assert_eq!((barn.entry.splats, barn.entry.rotate_z_180), (10, true));
    assert_eq!(barn.entry.creator, "someone");
    // Rotated 180 degrees about Z: x and y are negated.
    let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4);
    assert!(
        near(barn.facts.bounds_min_m, [-10.0, -10.0, 0.0]),
        "{:?}",
        barn.facts
    );
    assert!(
        near(barn.facts.bounds_max_m, [0.0, 0.0, 10.0]),
        "{:?}",
        barn.facts
    );

    let town = catalog.level("bbbbbbbb").expect("served");
    assert_eq!(town.entry.format, LevelFormat::StreamedSog);
    assert_eq!((town.entry.splats, town.entry.rotate_z_180), (100, false));
    assert_eq!(town.facts.bounds_min_m, [-1.0, -1.0, -1.0]);
    assert_eq!(town.facts.bounds_max_m, [3.0, 3.0, 3.0]);
    assert_eq!(catalog.list().levels.len(), 2);
}

#[test]
fn refused_entries_are_skipped_with_their_cause() {
    let directory = catalog_directory();
    let catalog = LevelCatalog::load(directory.path()).expect("a catalog");
    let skipped: Vec<(&str, SkipCause)> = catalog
        .skipped()
        .iter()
        .map(|level| (level.id.as_str(), level.cause))
        .collect();
    assert_eq!(
        skipped,
        [
            ("BAD", SkipCause::InvalidId),
            ("aaaaaaaa", SkipCause::InvalidId),
            ("cccccccc", SkipCause::UnknownFormat),
            ("dddddddd", SkipCause::ManifestUnreadable),
            ("eeeeeeee", SkipCause::Manifest(LevelError::InvalidManifest)),
            ("ffffffff", SkipCause::Manifest(LevelError::EmptyLevel)),
        ]
    );
}

#[test]
fn level_files_resolve_only_inside_a_served_level() {
    let directory = catalog_directory();
    let catalog = LevelCatalog::load(directory.path()).expect("a catalog");
    let path = catalog
        .file_path("aaaaaaaa", "means_l.webp")
        .expect("a level file");
    assert_eq!(path, directory.path().join("aaaaaaaa").join("means_l.webp"));
    assert!(catalog.file_path("bbbbbbbb", "0_0/meta.json").is_ok());
    assert_eq!(
        catalog.file_path("cccccccc", "meta.json"),
        Err(FileError::UnknownLevel)
    );
    for refused in [
        "",
        "../catalog.json",
        "a/../b",
        ".hidden",
        "a//b",
        "a\\b",
        "x/y/z/w/v",
        "me ta.json",
    ] {
        assert_eq!(
            catalog.file_path("aaaaaaaa", refused),
            Err(FileError::InvalidPath),
            "{refused}"
        );
    }
}

#[test]
fn a_missing_or_unknown_catalog_is_an_error() {
    let directory = tempfile::tempdir().expect("temporary folder");
    assert!(matches!(
        LevelCatalog::load(directory.path()),
        Err(CatalogError::Unreadable { .. })
    ));
    write(
        directory.path(),
        "catalog.json",
        r#"{"version": 2, "levels": []}"#,
    );
    assert!(matches!(
        LevelCatalog::load(directory.path()),
        Err(CatalogError::InvalidCatalog)
    ));
}
