use std::sync::Arc;

use serde_json::json;

use df_content::persona::PersonaState;

use super::document::{
    DOCUMENT_SCHEMA, GallerySidecar, MAXIMUM_GALLERIES, MAXIMUM_NAMES, SEGMENT_INVENTORY,
    SEGMENT_MEMORY, SEGMENT_NAMES, SEGMENT_PERSONA, SEGMENT_PLACE, WorldDecodeError, WorldDelta,
    WorldDocument, WorldPart, WorldRefusal, WorldState,
};
use super::inventory::{Inventory, InventoryItem, ItemUse, OwnerKind};
use super::memory::MemoryBook;
use crate::engine::commit::Segments;

fn inventory(owner: &str, kind: OwnerKind, items: &[(&str, u64)]) -> Inventory {
    let items = items
        .iter()
        .map(|(id, count)| InventoryItem {
            id: (*id).to_owned(),
            name: id.replace('_', " "),
            look: format!("the {id} as it looks"),
            usage: ItemUse::Consumed,
            count: *count,
            price_cp: None,
            coin: None,
        })
        .collect();
    Inventory::new(owner, kind, items).expect("a valid inventory")
}

fn persona_state(id: &str, turn: u32) -> PersonaState {
    PersonaState {
        id: id.to_owned(),
        turn,
        ..PersonaState::default()
    }
}

fn stocked() -> WorldDocument {
    let mut document = WorldDocument::default();
    document
        .apply(&WorldDelta::inventories(
            vec![("hero".to_owned(), None), ("shop".to_owned(), None)],
            vec![
                inventory("hero", OwnerKind::Character, &[("coin", 10)]),
                inventory("shop", OwnerKind::Shop, &[("rope", 1)]),
            ],
        ))
        .expect("the first write meets an empty world");
    document
}

fn sidecar() -> GallerySidecar {
    GallerySidecar {
        schema: 1,
        owner: "danny".to_owned(),
        picture: "gallery-danny-1.png".to_owned(),
        members: vec!["scene-1".to_owned()],
        pictures: vec!["a.png".to_owned()],
        columns: 1,
        rows: 1,
    }
}

fn full() -> WorldDocument {
    let mut document = stocked();
    document
        .apply(&WorldDelta::persona(
            "innkeeper",
            None,
            Some(persona_state("innkeeper", 4)),
        ))
        .unwrap();
    document.apply(&WorldDelta::name("Mara")).unwrap();
    document
        .apply(&WorldDelta::memory(
            "danny",
            None,
            MemoryBook::new("danny").unwrap(),
        ))
        .unwrap();
    document
        .apply(&WorldDelta::sidecar("gallery-danny-1", None, sidecar()))
        .unwrap();
    let state = WorldState {
        place: Some("market".to_owned()),
        ..WorldState::default()
    };
    document
        .apply(&WorldDelta::place(WorldState::default(), state))
        .unwrap();
    document
}

fn segments_of(document: &WorldDocument) -> Segments {
    let mut segments = Segments::default();
    for (name, bytes) in document.segments().expect("encodes") {
        segments.insert(name, bytes.to_vec());
    }
    segments
}

#[test]
fn a_change_planned_from_a_replaced_snapshot_is_a_conflict_and_changes_nothing() {
    let mut document = stocked();
    let planned_from = document.inventories.get("shop").cloned();
    document
        .apply(&WorldDelta::inventories(
            vec![("shop".to_owned(), planned_from.clone())],
            vec![inventory("shop", OwnerKind::Shop, &[("rope", 0)])],
        ))
        .expect("the first change meets what it read");
    let after_first = document.clone();

    let refused = document.apply(&WorldDelta::inventories(
        vec![("shop".to_owned(), planned_from)],
        vec![inventory("shop", OwnerKind::Shop, &[("rope", 5)])],
    ));

    assert_eq!(
        refused,
        Err(WorldRefusal::Conflict {
            part: WorldPart::Inventory
        })
    );
    assert_eq!(
        document, after_first,
        "a refused change leaves the world as it was"
    );
}

#[test]
fn a_persona_state_a_book_or_a_place_planned_from_a_stale_read_is_refused() {
    let mut document = stocked();
    document
        .apply(&WorldDelta::persona(
            "innkeeper",
            None,
            Some(persona_state("innkeeper", 1)),
        ))
        .unwrap();
    let stale = WorldDelta::persona("innkeeper", None, Some(persona_state("innkeeper", 2)));

    assert_eq!(
        document.apply(&stale),
        Err(WorldRefusal::Conflict {
            part: WorldPart::Persona
        })
    );
    assert_eq!(document.personas["innkeeper"].turn, 1);
    let book = MemoryBook::new("danny").unwrap();
    assert_eq!(
        document.apply(&WorldDelta::memory("danny", Some(book.clone()), book)),
        Err(WorldRefusal::Conflict {
            part: WorldPart::Memory
        })
    );
    let state = WorldState {
        place: Some("market".to_owned()),
        ..WorldState::default()
    };
    assert_eq!(
        document.apply(&WorldDelta::place(state.clone(), state)),
        Err(WorldRefusal::Conflict {
            part: WorldPart::Place
        })
    );
    assert_eq!(
        document.apply(&WorldDelta::sidecar("sheet", Some(sidecar()), sidecar())),
        Err(WorldRefusal::Conflict {
            part: WorldPart::Galleries
        })
    );
}

#[test]
fn the_writes_of_one_delta_apply_together_or_not_at_all() {
    let mut document = stocked();
    let before = document.clone();
    let expect_hero = document.inventories.get("hero").cloned();
    // The first write would hold; the second names a sidecar that is not there.
    let delta = WorldDelta::inventories(
        vec![("hero".to_owned(), expect_hero.clone())],
        vec![inventory("hero", OwnerKind::Character, &[("coin", 9)])],
    )
    .then(WorldDelta::sidecar("sheet", Some(sidecar()), sidecar()));

    assert_eq!(
        document.apply(&delta),
        Err(WorldRefusal::Conflict {
            part: WorldPart::Galleries
        })
    );
    assert_eq!(document, before, "the hero's coin is not spent");

    let delta = WorldDelta::inventories(
        vec![("hero".to_owned(), expect_hero)],
        vec![inventory("hero", OwnerKind::Character, &[("coin", 9)])],
    )
    .then(WorldDelta::sidecar("sheet", None, sidecar()));
    document.apply(&delta).expect("both hold");
    assert_eq!(document.inventories["hero"].items[0].count, 9);
    assert!(document.galleries.contains_key("sheet"));
}

#[test]
fn a_write_that_changes_nothing_clones_nothing_and_a_write_clones_only_its_part() {
    let mut document = full();
    let published = document.clone();

    document.apply(&WorldDelta::name("Mara")).unwrap();
    assert!(
        Arc::ptr_eq(&document.names, &published.names),
        "a name already given is given: no part is copied"
    );
    document.apply(&WorldDelta::name("Aldric")).unwrap();

    assert!(!Arc::ptr_eq(&document.names, &published.names));
    assert!(Arc::ptr_eq(&document.inventories, &published.inventories));
    assert!(Arc::ptr_eq(&document.memory, &published.memory));
    assert!(Arc::ptr_eq(&document.personas, &published.personas));
    assert_eq!(published.names.len(), 1, "a reader's snapshot never moves");
}

#[test]
fn a_segment_is_encoded_once_until_its_part_changes() {
    let mut document = full();
    let first = document.segments().unwrap();
    let again = document.segments().unwrap();
    for (before, after) in first.iter().zip(&again) {
        assert!(Arc::ptr_eq(&before.1, &after.1), "{}", before.0);
    }

    document.apply(&WorldDelta::name("Aldric")).unwrap();
    let changed = document.segments().unwrap();

    for (before, after) in first.iter().zip(&changed) {
        assert_eq!(
            Arc::ptr_eq(&before.1, &after.1),
            before.0 != SEGMENT_NAMES,
            "{}: only the names segment is encoded again",
            before.0
        );
    }
    assert!(document.encoded_size().unwrap() > 0);
}

#[test]
fn the_names_have_a_bound() {
    let mut document = WorldDocument::default();
    for number in 0..MAXIMUM_NAMES {
        document
            .apply(&WorldDelta::name(&format!("Name {number}")))
            .unwrap();
    }

    assert_eq!(
        document.apply(&WorldDelta::name("One more")),
        Err(WorldRefusal::Full {
            part: WorldPart::Names
        })
    );
    document
        .apply(&WorldDelta::name("Name 0"))
        .expect("a name already given is not another");
}

#[test]
fn the_gallery_sheets_have_a_bound() {
    let mut document = WorldDocument::default();
    for number in 0..MAXIMUM_GALLERIES {
        document
            .apply(&WorldDelta::sidecar(
                &format!("sheet-{number}"),
                None,
                sidecar(),
            ))
            .unwrap();
    }

    assert_eq!(
        document.apply(&WorldDelta::sidecar("one-more", None, sidecar())),
        Err(WorldRefusal::Full {
            part: WorldPart::Galleries
        })
    );
    assert_eq!(
        document.galleries.len(),
        MAXIMUM_GALLERIES,
        "nothing was added"
    );
    // A sheet already kept is replaced, not another.
    let kept = document.galleries["sheet-0"].clone();
    document
        .apply(&WorldDelta::sidecar("sheet-0", Some(kept), sidecar()))
        .expect("a sheet already kept is not another");
}

#[test]
fn a_document_round_trips_through_its_segments_and_equal_documents_give_equal_bytes() {
    let document = full();

    let written = document.segments().expect("encodes");
    let again = document.clone().segments().expect("encodes");
    assert_eq!(written, again);

    assert_eq!(
        WorldDocument::from_segments(&segments_of(&document)),
        Ok(document)
    );
}

#[test]
fn a_store_from_before_the_world_was_checkpointed_reads_as_an_empty_world() {
    let mut segments = Segments::default();
    segments.insert("engine", b"{}".to_vec());

    assert_eq!(
        WorldDocument::from_segments(&segments),
        Ok(WorldDocument::default())
    );
}

#[test]
fn a_partial_set_of_segments_is_refused_and_never_filled_with_empty_parts() {
    let whole = segments_of(&full());
    for kept in [
        SEGMENT_INVENTORY,
        SEGMENT_MEMORY,
        SEGMENT_NAMES,
        SEGMENT_PERSONA,
        SEGMENT_PLACE,
    ] {
        let mut partial = Segments::default();
        for (name, bytes) in whole.iter() {
            if name != kept {
                partial.insert(name, bytes.to_vec());
            }
        }
        assert_eq!(
            WorldDocument::from_segments(&partial),
            Err(WorldDecodeError::Missing { segment: kept }),
            "without {kept}"
        );
    }
}

fn with_segment(name: &str, value: serde_json::Value) -> Segments {
    let whole = segments_of(&full());
    let mut segments = Segments::default();
    for (kept, bytes) in whole.iter() {
        if kept == name {
            segments.insert(name, serde_json::to_vec(&value).unwrap());
        } else {
            segments.insert(kept, bytes.to_vec());
        }
    }
    segments
}

#[test]
fn a_segment_of_another_schema_or_shape_is_refused_by_name() {
    assert_eq!(
        WorldDocument::from_segments(&with_segment(
            SEGMENT_NAMES,
            json!({"schema": DOCUMENT_SCHEMA + 1, "names": []})
        )),
        Err(WorldDecodeError::Unsupported {
            segment: SEGMENT_NAMES,
            schema: DOCUMENT_SCHEMA + 1
        })
    );
    assert_eq!(
        WorldDocument::from_segments(&with_segment(
            SEGMENT_PERSONA,
            json!({"schema": 1, "states": {}, "extra": true})
        )),
        Err(WorldDecodeError::Malformed {
            segment: SEGMENT_PERSONA
        })
    );
}

#[test]
fn what_the_old_file_readers_refused_is_refused_at_decode() {
    let whole = segments_of(&full());
    let read = |name: &str| -> serde_json::Value {
        serde_json::from_slice(whole.get(name).unwrap()).unwrap()
    };

    // An owner key that is not an id, and a document that names another owner than its key.
    let mut inventories = read(SEGMENT_INVENTORY);
    let hero = inventories["owners"]["hero"].clone();
    inventories["owners"]["Not An Id"] = hero.clone();
    assert_eq!(
        WorldDocument::from_segments(&with_segment(SEGMENT_INVENTORY, inventories)),
        Err(WorldDecodeError::Invalid {
            segment: SEGMENT_INVENTORY
        })
    );
    let mut inventories = read(SEGMENT_INVENTORY);
    inventories["owners"]["shop"] = hero;
    assert_eq!(
        WorldDocument::from_segments(&with_segment(SEGMENT_INVENTORY, inventories)),
        Err(WorldDecodeError::Invalid {
            segment: SEGMENT_INVENTORY
        })
    );
    // An inventory that fails its own check (a count of an item twice).
    let mut inventories = read(SEGMENT_INVENTORY);
    let item = inventories["owners"]["hero"]["items"][0].clone();
    inventories["owners"]["hero"]["items"] = json!([item.clone(), item]);
    assert_eq!(
        WorldDocument::from_segments(&with_segment(SEGMENT_INVENTORY, inventories)),
        Err(WorldDecodeError::Invalid {
            segment: SEGMENT_INVENTORY
        })
    );
    // An index that is not the owners'.
    let mut inventories = read(SEGMENT_INVENTORY);
    inventories["index"] = json!([]);
    assert_eq!(
        WorldDocument::from_segments(&with_segment(SEGMENT_INVENTORY, inventories)),
        Err(WorldDecodeError::Invalid {
            segment: SEGMENT_INVENTORY
        })
    );
    // A book under another owner's key.
    let mut memory = read(SEGMENT_MEMORY);
    let book = memory["books"]["danny"].clone();
    memory["books"]["mira"] = book;
    assert_eq!(
        WorldDocument::from_segments(&with_segment(SEGMENT_MEMORY, memory)),
        Err(WorldDecodeError::Invalid {
            segment: SEGMENT_MEMORY
        })
    );
    // A persona state of another persona than its key.
    let mut personas = read(SEGMENT_PERSONA);
    let state = personas["states"]["innkeeper"].clone();
    personas["states"]["wizard"] = state;
    assert_eq!(
        WorldDocument::from_segments(&with_segment(SEGMENT_PERSONA, personas)),
        Err(WorldDecodeError::Invalid {
            segment: SEGMENT_PERSONA
        })
    );
}

#[test]
fn the_documents_are_the_json_the_old_files_held_with_their_index() {
    let document = stocked();

    let held = serde_json::to_value(&document.inventories["shop"]).unwrap();

    assert_eq!(
        held,
        json!({
            "schema": 1,
            "owner": "shop",
            "kind": "shop",
            "items": [{
                "id": "rope", "name": "rope", "look": "the rope as it looks",
                "use": "consumed", "count": 1
            }]
        })
    );
    let segments = document.segments().unwrap();
    let (_, bytes) = segments
        .iter()
        .find(|(name, _)| *name == SEGMENT_INVENTORY)
        .unwrap();
    let wire: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    assert_eq!(wire["schema"], 1);
    assert_eq!(wire["owners"]["shop"], held);
    assert_eq!(
        wire["index"],
        json!([
            {"owner": "hero", "kind": "character", "items": 1, "units": 10},
            {"owner": "shop", "kind": "shop", "items": 1, "units": 1}
        ])
    );
    let memory = full().segments().unwrap();
    let (_, bytes) = memory
        .iter()
        .find(|(name, _)| *name == SEGMENT_MEMORY)
        .unwrap();
    let wire: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    assert_eq!(wire["index"][0]["owner"], "danny");
    assert_eq!(wire["index"][0]["next_seq"], 1);
}
