//! A gallery sheet's picture is renamed into place only after its sidecar is committed (F2): a
//! compose that loses a race never replaces the winner's picture.

use super::operations::{Prepared, gallery_picture_name, publish_sheet};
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
        operation: None,
        new_scope: None,
    }
}

#[test]
fn the_sidecar_is_committed_only_over_a_picture_that_exists_and_the_loser_never_touches_the_winners()
 {
    let media = tempfile::tempdir().expect("a library");
    let book = WorldBook::in_memory();
    // Each picture is stored under the name its bytes give it, before anything is committed.
    std::fs::write(media.path().join("sheet-aaaa.png"), b"winner").unwrap();
    std::fs::write(media.path().join("sheet-bbbb.png"), b"loser").unwrap();
    // Both were planned when the name was free.
    let (first, second) = (
        prepared("sheet", "sheet-aaaa.png"),
        prepared("sheet", "sheet-bbbb.png"),
    );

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
    assert!(
        !media.path().join("sheet-bbbb.png").exists(),
        "the loser's picture is removed"
    );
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

/// A sheet whose save the table could not confirm may be in the head: its picture stays, and the
/// head that did take it names a file that is there.
#[cfg(feature = "dev-surfaces")]
#[tokio::test]
async fn a_sheet_whose_save_was_not_confirmed_keeps_its_picture_and_the_head_names_a_file_that_is_there()
 {
    use crate::engine::commit::ScriptedCommit;
    use crate::engine::fixtures::{RigOptions, rig_with, story_rig_on};
    use std::time::Duration;

    let rig = rig_with(RigOptions {
        script: vec![ScriptedCommit::Lands],
        ..RigOptions::default()
    });
    let book = rig.handle.world().clone();
    let media = tempfile::tempdir().expect("a library");
    std::fs::write(media.path().join("sheet-aaaa.png"), b"picture").unwrap();
    let (directory, owned) = (media.path().to_path_buf(), book.clone());

    let answered = tokio::task::spawn_blocking(move || {
        publish_sheet(&directory, &owned, prepared("sheet", "sheet-aaaa.png"))
    })
    .await
    .expect("the task ran");

    assert_eq!(
        answered.err(),
        Some(MemoryError::NotSaved {
            cause: WorldCommitError::Unconfirmed
        })
    );
    assert!(
        media.path().join("sheet-aaaa.png").is_file(),
        "an unconfirmed save never removes the picture a landed sidecar names"
    );
    rig.handle.stop(Duration::from_secs(10)).await;
    let store = std::sync::Arc::clone(&rig.store);
    drop(rig);
    let restarted = story_rig_on(store).expect("the store opens over the head that moved");
    let kept = &restarted.handle.world().snapshot().galleries["sheet"];
    assert_eq!(kept.picture, "sheet-aaaa.png");
    assert!(media.path().join(&kept.picture).is_file());
}

#[test]
fn two_campaigns_sharing_a_media_root_never_name_one_picture_so_a_refusal_removes_only_its_own() {
    let media = tempfile::tempdir().expect("a shared library");
    // The same sheet of the same name and bytes, composed by two campaigns.
    let (first, second) = (
        gallery_picture_name("campaign-a", "sheet", b"same bytes"),
        gallery_picture_name("campaign-b", "sheet", b"same bytes"),
    );
    assert_ne!(
        first, second,
        "the picture of one campaign is not the other's"
    );
    assert_eq!(
        first,
        gallery_picture_name("campaign-a", "sheet", b"same bytes")
    );

    // The first keeps its sheet; the second's save is refused for good (a sidecar of the name
    // moved on) and takes away its own file only.
    let (book_a, book_b) = (WorldBook::in_memory(), WorldBook::in_memory());
    std::fs::write(media.path().join(&first), b"a").unwrap();
    std::fs::write(media.path().join(&second), b"b").unwrap();
    publish_sheet(media.path(), &book_a, prepared("sheet", &first)).expect("kept");
    let mut stale = prepared("sheet", &second);
    stale.sidecar_before = book_a.snapshot().galleries.get("sheet").cloned();
    let lost = publish_sheet(media.path(), &book_b, stale);

    assert!(lost.is_err());
    assert!(
        media.path().join(&first).is_file(),
        "the other campaign's picture stays"
    );
    assert!(
        !media.path().join(&second).exists(),
        "only its own file went"
    );
}
