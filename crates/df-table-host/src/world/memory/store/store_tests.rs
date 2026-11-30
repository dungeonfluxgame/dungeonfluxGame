use super::{keep_gallery, read_book, transact};
use crate::world::book::{WorldBook, WorldCommitError};
use crate::world::document::{GallerySidecar, WorldPart};
use crate::world::memory::{MemoryBook, MemoryError};

fn sidecar(picture: &str) -> GallerySidecar {
    GallerySidecar {
        schema: 1,
        owner: "danny".to_owned(),
        picture: picture.to_owned(),
        members: vec!["scene-1".to_owned()],
        pictures: vec!["a.png".to_owned()],
        columns: 1,
        rows: 1,
    }
}

fn book_with_owner() -> WorldBook {
    let book = WorldBook::in_memory();
    transact(&book, "danny", |_| {
        Ok((MemoryBook::new("danny").expect("a book"), ()))
    })
    .expect("kept");
    book
}

fn conflict() -> MemoryError {
    MemoryError::NotSaved {
        cause: WorldCommitError::Conflict {
            part: WorldPart::Galleries,
        },
    }
}

#[test]
fn a_sheet_is_kept_with_its_counter_in_one_change_after_its_picture_is_stored() {
    let book = book_with_owner();

    keep_gallery(
        &book,
        ("danny", "gallery-danny-1"),
        Some(1),
        None,
        sidecar("gallery-danny-1.png"),
        (None, None),
    )
    .expect("kept");

    let world = book.snapshot();
    assert_eq!(world.memory["danny"].galleries, 1);
    assert!(world.galleries.contains_key("gallery-danny-1"));
}

#[test]
fn a_number_taken_meanwhile_or_a_sidecar_replaced_meanwhile_keeps_nothing() {
    let book = book_with_owner();
    keep_gallery(
        &book,
        ("danny", "gallery-danny-1"),
        Some(1),
        None,
        sidecar("gallery-danny-1.png"),
        (None, None),
    )
    .expect("kept");
    let before = book.snapshot();

    // A second sheet planned with the same number: the counter is no longer at it.
    let same_number = keep_gallery(
        &book,
        ("danny", "gallery-danny-1"),
        Some(1),
        None,
        sidecar("other.png"),
        (None, None),
    );
    // A sheet named by its maker, planned when the name was free, kept after another took it.
    let stale_name = keep_gallery(
        &book,
        ("danny", "gallery-danny-1"),
        None,
        None,
        sidecar("other.png"),
        (None, None),
    );

    assert_eq!(same_number, Err(conflict()));
    assert_eq!(stale_name, Err(conflict()));
    assert_eq!(
        book.snapshot(),
        before,
        "neither the counter nor the sidecar moved"
    );
    assert_eq!(read_book(&book, "danny").expect("book").galleries, 1);
}
