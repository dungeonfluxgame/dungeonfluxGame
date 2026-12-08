use crate::party::{PartyError, hero_names, read_party};

#[test]
fn a_folder_gives_its_hero_sheets_in_name_order() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let write = |name: &str, text: &str| {
        std::fs::write(folder.path().join(name), text).expect("written");
    };
    write(
        "sheet-hero-4.json",
        r#"{ "id": "hero-4", "name": "Mira Vale" }"#,
    );
    write(
        "sheet-hero-3.json",
        r#"{ "id": "hero-3", "name": "Kaelen" }"#,
    );
    write("frames-1-checkpoint.json", r#"{ "not": "a sheet" }"#);
    let party = read_party(folder.path()).expect("two sheets");
    assert_eq!(hero_names(&party), ["Kaelen", "Mira_Vale"]);
    let one = read_party(&folder.path().join("sheet-hero-4.json")).expect("one sheet");
    assert_eq!(one.len(), 1);
}

#[test]
fn a_bad_or_empty_party_is_refused() {
    let folder = tempfile::tempdir().expect("temporary folder");
    assert!(matches!(
        read_party(folder.path()),
        Err(PartyError::Empty(_))
    ));
    let list = folder.path().join("sheet-list.json");
    std::fs::write(&list, "[1, 2]").expect("written");
    assert_eq!(read_party(&list), Err(PartyError::NotASheet(list.clone())));
    std::fs::write(&list, "{ broken").expect("written");
    assert!(matches!(read_party(&list), Err(PartyError::Unreadable(..))));
    assert!(matches!(
        read_party(&folder.path().join("missing.json")),
        Err(PartyError::Unreadable(..))
    ));
}
