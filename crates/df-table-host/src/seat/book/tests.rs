use df_playground::look::wire::{PackItem, PackStatus};
use df_playground::seat::wire::hex_digits;

use crate::seat::key::KeyHash;

use super::types::SEAT_BOOK_FILE;
use super::*;

#[test]
fn host_seat_persists_and_stays_backward_compatible_with_legacy_seat_book() {
    let dir = tempfile::tempdir().unwrap();
    let key_hash = KeyHash::of(&hex_digits(&[0x42; 32]));

    // Legacy seat-book.json without `host_seat` loads cleanly with `host_seat == None`.
    let legacy_json = serde_json::json!({
        "seats": [{
            "key": key_hash,
            "seat": 1,
            "holder": { "kind": "guest" },
            "name": "Alice",
            "joined_ms": 100,
            "last_seen_ms": 100
        }]
    });
    std::fs::write(
        dir.path().join(SEAT_BOOK_FILE),
        serde_json::to_vec_pretty(&legacy_json).unwrap(),
    )
    .unwrap();
    let mut books = Books::load(dir.path()).expect("loads legacy seat-book.json");
    assert_eq!(books.host_seat(), None);

    // Persisting host_seat = Some(1) survives reload.
    books.set_host_seat(Some(1));
    let write = books.write_of(Book::Seats).unwrap();
    write_book(dir.path(), &write).unwrap();

    let reloaded = Books::load(dir.path()).expect("reloads seat-book.json with host_seat");
    assert_eq!(reloaded.host_seat(), Some(1));

    // If the host seat is removed from seats, reload ignores the stale host_seat.
    let mut cleared = reloaded;
    assert!(cleared.free(1).is_some());
    assert_eq!(cleared.host_seat(), None);
    let write = cleared.write_of(Book::Seats).unwrap();
    write_book(dir.path(), &write).unwrap();
    let after_free = Books::load(dir.path()).unwrap();
    assert_eq!(after_free.host_seat(), None);
}

#[test]
fn cross_session_account_heroes_mirror_and_import_with_media() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("assets");
    let media_dir = root.join("media");
    let session_a = root.join("sessions").join("sess_a").join("players");
    let session_b = root.join("sessions").join("sess_b").join("players");
    std::fs::create_dir_all(&media_dir).unwrap();
    std::fs::create_dir_all(&session_a).unwrap();
    std::fs::create_dir_all(&session_b).unwrap();

    let png_bytes = b"\x89PNG\r\n\x1a\nfake-portrait";
    std::fs::write(media_dir.join("portrait-hero-1.png"), png_bytes).unwrap();
    std::fs::write(media_dir.join("head-hero-1.png"), b"head-bytes").unwrap();

    let alice_key = KeyHash::of(&hex_digits(&[0x11; 32]));
    let mut books_a = Books::load(&session_a).unwrap();
    books_a.seat_with_account(&alice_key, 1, "Alice", "acct_alice".to_owned(), 1_000);
    let hero = books_a
        .add_hero(1, "Lyra", "Elf", "Wizard")
        .expect("adds hero");
    books_a
        .lock_hero(hero.id, Some("portrait-hero-1.png".to_owned()), None)
        .unwrap();
    books_a
        .set_pack(
            hero.id,
            PackItem::Headshot,
            PackStatus::Ready {
                picture: "head-hero-1.png".to_owned(),
            },
        )
        .unwrap();
    mirror_account_heroes(&session_a, &books_a.account_heroes_snapshot());

    // Remove original files from shared media dir to prove media mirror restores them too.
    std::fs::remove_file(media_dir.join("portrait-hero-1.png")).unwrap();
    std::fs::remove_file(media_dir.join("head-hero-1.png")).unwrap();

    // Session B imports Alice's hero cleanly and restores portrait/head media.
    let mut books_b = Books::load(&session_b).unwrap();
    let alice_key_b = KeyHash::of(&hex_digits(&[0x22; 32]));
    books_b.seat_with_account(&alice_key_b, 1, "Alice", "acct_alice".to_owned(), 2_000);
    let mirrors = load_account_hero_mirrors(&session_b, "acct_alice");
    assert_eq!(mirrors.len(), 1);
    assert!(
        books_b
            .merge_account_mirrors(&alice_key_b, mirrors)
            .unwrap()
    );

    let imported = books_b.heroes_of(&alice_key_b).unwrap();
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].name, "Lyra");
    assert_eq!(imported[0].portrait.as_deref(), Some("portrait-hero-1.png"));
    assert_eq!(
        std::fs::read(media_dir.join("portrait-hero-1.png")).unwrap(),
        png_bytes
    );
    assert_eq!(
        std::fs::read(media_dir.join("head-hero-1.png")).unwrap(),
        b"head-bytes"
    );

    // Second import is idempotent (no duplicate hero created).
    let mirrors_again = load_account_hero_mirrors(&session_b, "acct_alice");
    assert!(
        !books_b
            .merge_account_mirrors(&alice_key_b, mirrors_again)
            .unwrap()
    );
    assert_eq!(books_b.heroes_of(&alice_key_b).unwrap().len(), 1);
}
