//! A gallery sheet's picture is renamed into place only after its sidecar is committed (F2): a
//! compose that loses a race never replaces the winner's picture.

use super::operations::{Prepared, publish_sheet};
use crate::world::book::{WorldBook, WorldCommitError};
use crate::world::document::WorldPart;
use crate::world::memory::MemoryError;

fn prepared(name: &str, picture: &str) -> Prepared {
    Prepared {
        owner: "danny".to_owned(),
        name: name.to_owned(),
        members: vec!["scene-1".to_owned()],
        pictures: vec!["a.png".to_owned()],
        columns: 1,
        rows: 1,
        sheet: Vec::new(),
        picture: picture.to_owned(),
        auto_number: None,
        sidecar_before: None,
    }
}

#[test]
fn the_sidecar_is_committed_only_over_a_picture_that_exists_and_the_loser_never_touches_the_winners() {
    let media = tempfile::tempdir().expect("a library");
    let book = WorldBook::in_memory();
    // Each picture is stored under the name its bytes give it, before anything is committed.
    std::fs::write(media.path().join("sheet-aaaa.png"), b"winner").unwrap();
    std::fs::write(media.path().join("sheet-bbbb.png"), b"loser").unwrap();
    // Both were planned when the name was free.
    let (first, second) = (prepared("sheet", "sheet-aaaa.png"), prepared("sheet", "sheet-bbbb.png"));

    publish_sheet(media.path(), &book, first).expect("the winner is kept");
    let lost = publish_sheet(media.path(), &book, second);

    assert_eq!(
        lost.err(),
        Some(MemoryError::NotSaved {
            cause: WorldCommitError::Conflict {
                part: WorldPart::Galleries
            }
        })
    );
    let kept = &book.snapshot().galleries["sheet"];
    assert_eq!(kept.picture, "sheet-aaaa.png");
    assert_eq!(
        std::fs::read(media.path().join(&kept.picture)).unwrap(),
        b"winner",
        "the metadata points at a file that exists, with the winner's bytes"
    );
    assert!(!media.path().join("sheet-bbbb.png").exists(), "the loser's picture is removed");
}

#[test]
fn a_loser_with_the_winners_very_picture_leaves_it_in_place() {
    let media = tempfile::tempdir().expect("a library");
    let book = WorldBook::in_memory();
    std::fs::write(media.path().join("sheet-aaaa.png"), b"same bytes").unwrap();
    publish_sheet(media.path(), &book, prepared("sheet", "sheet-aaaa.png")).expect("kept");

    let lost = publish_sheet(media.path(), &book, prepared("sheet", "sheet-aaaa.png"));

    assert!(lost.is_err());
    assert!(
        media.path().join("sheet-aaaa.png").exists(),
        "the world names it: it is never removed"
    );
}

#[test]
fn a_sheet_that_was_not_saved_leaves_no_picture_at_all() {
    let media = tempfile::tempdir().expect("a library");
    // No owner book exists, so a sheet named by its number cannot take the counter.
    let book = WorldBook::in_memory();
    std::fs::write(media.path().join("gallery-danny-1-cccc.png"), b"sheet").unwrap();
    let mut numbered = prepared("gallery-danny-1", "gallery-danny-1-cccc.png");
    numbered.auto_number = Some(1);

    let refused = publish_sheet(media.path(), &book, numbered);

    assert!(refused.is_err());
    assert!(!media.path().join("gallery-danny-1-cccc.png").exists());
}
