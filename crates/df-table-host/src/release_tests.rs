use crate::release::{
    EntryId, MAXIMUM_RELEASE_FILE_BYTES, ReleaseEntry, ReleaseError, assets_digest, read,
};

fn entry(id: EntryId, path: &str, sha256: &str) -> ReleaseEntry {
    ReleaseEntry {
        id,
        path: path.to_owned(),
        sha256: sha256.to_owned(),
    }
}

#[test]
fn the_assets_digest_does_not_depend_on_the_order_and_changes_with_every_part_of_an_entry() {
    let boot = entry(EntryId::Boot, "boot.js", &"a".repeat(64));
    let loader = entry(EntryId::Pkg, "client.js", &"b".repeat(64));
    let module = entry(EntryId::Pkg, "client_bg.wasm", &"c".repeat(64));
    let digest = assets_digest(&[boot.clone(), loader.clone(), module.clone()]);
    assert_eq!(digest.len(), 64);
    assert_eq!(
        digest,
        assets_digest(&[module.clone(), boot.clone(), loader.clone()])
    );
    for changed in [
        entry(EntryId::Pkg, "boot.js", &"a".repeat(64)),
        entry(EntryId::Boot, "boot2.js", &"a".repeat(64)),
        entry(EntryId::Boot, "boot.js", &"d".repeat(64)),
    ] {
        assert_ne!(
            digest,
            assets_digest(&[changed, loader.clone(), module.clone()])
        );
    }
    assert_ne!(digest, assets_digest(&[boot, loader]));
}

#[test]
fn a_release_file_is_read_strictly_and_its_faults_are_typed() {
    let directory = tempfile::tempdir().expect("a directory");
    let file = directory.path().join("release.json");
    assert_eq!(read(&file).err(), Some(ReleaseError::Missing));
    let write = |text: &str| std::fs::write(&file, text).expect("a file");
    write("not json");
    assert_eq!(read(&file).err(), Some(ReleaseError::Malformed));
    // An entry with a field of its own is refused; other top-level fields (the portal's) are not.
    write(concat!(
        r#"{"revision":"r","assets_digest":"d","#,
        r#""entries":[{"id":"boot","path":"b","sha256":"s","x":1}]}"#,
    ));
    assert_eq!(read(&file).err(), Some(ReleaseError::Malformed));
    write(concat!(
        r#"{"revision":"r","assets_digest":"d","#,
        r#""entries":[{"id":"other","path":"b","sha256":"s"}]}"#,
    ));
    assert_eq!(read(&file).err(), Some(ReleaseError::Malformed));
    write(r#"{"revision":"r","assets_digest":"d","catalog_digest":"c","entries":[]}"#);
    assert_eq!(read(&file).expect("read").revision, "r");
    write(&" ".repeat(usize::try_from(MAXIMUM_RELEASE_FILE_BYTES).expect("fits") + 1));
    assert_eq!(read(&file).err(), Some(ReleaseError::TooLarge));
    // A directory in its place cannot be read.
    std::fs::remove_file(&file).expect("removes it");
    std::fs::create_dir(&file).expect("a directory");
    assert!(matches!(
        read(&file).err(),
        Some(ReleaseError::Unreadable(_))
    ));
}
