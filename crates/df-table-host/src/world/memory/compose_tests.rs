//! A gallery sheet's picture is renamed into place only after its sidecar is committed (F2): a
//! compose that loses a race never replaces the winner's picture.

use super::operations::{Prepared, publish_sheet};
use crate::world::book::{WorldBook, WorldCommitError};
use crate::world::document::WorldPart;
use crate::world::memory::MemoryError;

fn prepared(name: &str) -> Prepared {
    Prepared {
        owner: "danny".to_owned(),
        name: name.to_owned(),
        members: vec!["scene-1".to_owned()],
        pictures: vec!["a.png".to_owned()],
        columns: 1,
        rows: 1,
        sheet: Vec::new(),
        auto_number: None,
        sidecar_before: None,
    }
}

#[test]
fn the_compose_that_loses_never_replaces_the_winners_picture() {
    let media = tempfile::tempdir().expect("a library");
    let book = WorldBook::in_memory();
    std::fs::write(media.path().join("sheet-pending-0.png"), b"winner").unwrap();
    std::fs::write(media.path().join("sheet-pending-1.png"), b"loser").unwrap();
    // Both were planned when the name was free.
    let (first, second) = (prepared("sheet"), prepared("sheet"));

    publish_sheet(media.path(), &book, first, "sheet-pending-0.png").expect("the winner is kept");
    let lost = publish_sheet(media.path(), &book, second, "sheet-pending-1.png");

    assert_eq!(
        lost.err(),
        Some(MemoryError::NotSaved {
            cause: WorldCommitError::Conflict {
                part: WorldPart::Galleries
            }
        })
    );
    assert_eq!(
        std::fs::read(media.path().join("sheet.png")).unwrap(),
        b"winner"
    );
    assert!(
        !media.path().join("sheet-pending-1.png").exists(),
        "the loser's pending picture is removed"
    );
    assert!(!media.path().join("sheet-pending-0.png").exists());
    assert!(book.snapshot().galleries.contains_key("sheet"));
}

#[test]
fn a_sheet_that_was_not_saved_leaves_no_picture_at_all() {
    let media = tempfile::tempdir().expect("a library");
    // No owner book exists, so a sheet named by its number cannot take the counter.
    let book = WorldBook::in_memory();
    std::fs::write(media.path().join("gallery-danny-1-pending-0.png"), b"sheet").unwrap();
    let mut numbered = prepared("gallery-danny-1");
    numbered.auto_number = Some(1);

    let refused = publish_sheet(
        media.path(),
        &book,
        numbered,
        "gallery-danny-1-pending-0.png",
    );

    assert!(refused.is_err());
    assert!(!media.path().join("gallery-danny-1.png").exists());
    assert!(!media.path().join("gallery-danny-1-pending-0.png").exists());
}
