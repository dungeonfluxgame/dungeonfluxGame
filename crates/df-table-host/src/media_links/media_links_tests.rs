//! Which names of an answer a phone is given links to: only what the host put in picture fields.

use serde_json::json;

use super::named_media;

/// The names `value`'s picture fields give, in name order (an object's fields have no order).
fn named(value: &serde_json::Value) -> Vec<String> {
    let mut found = Vec::new();
    named_media(value, &mut found);
    found.sort();
    found
}

#[test]
fn a_note_that_spells_another_heros_file_name_gets_no_link() {
    let pages = json!({
        "kept": [
            {"id": "n1", "kind": "written", "seq": 1, "title": "Note", "text": "ref-6.png"},
            {"id": "n2", "kind": "snapped", "seq": 2, "title": "Snap", "text": "",
             "picture": "plate-quay.webp"}
        ],
        "people": [{"id": "dain", "name": "head-6.png", "portrait": "dain-rusk.webp"}],
        "places": [{"id": "quay", "name": "Quay", "plate": "quay-in-the-rain.webp"}],
        "insert": {"picture": "close-up.png", "caption": "ready-6.png"}
    });
    assert_eq!(
        named(&pages),
        [
            "close-up.png",
            "dain-rusk.webp",
            "plate-quay.webp",
            "quay-in-the-rain.webp"
        ],
        "only picture fields are read: a note, a name or a caption is never signed"
    );
}

#[test]
fn a_pack_item_and_a_frames_image_and_sounds_are_read_through_their_fields() {
    let answer = json!({
        "pack": {"headshot": {"status": "ready", "picture": "head-7.png"},
                 "sheet": {"status": "pending"}},
        "scene": {
            "phone_image": {"set": {"media": "letter.png", "caption": "a.png"}},
            "music": {"set": {"media": "rain.ogg", "target": "both"}},
            "cues": [{"id": 1, "media": "door.wav", "text": "bell.wav"}]
        }
    });
    assert_eq!(
        named(&answer),
        ["door.wav", "head-7.png", "letter.png", "rain.ogg"]
    );
}

#[test]
fn only_a_phones_own_answers_are_signed_and_never_a_fixture() {
    for own in [
        "/play",
        "/play/seat/view",
        "/play/seat/pages",
        "/play/look",
        "/playground/frame",
        "/tv/frame",
        "/s/0123456789abcdef0123456789abcdef/tv/frame",
        "/s/0123456789abcdef0123456789abcdef/play/seat/view",
    ] {
        assert!(super::signs_answers_of(own), "{own}");
    }
    for other in [
        "/playground/fixtures/roam.json",
        "/playground/fixtures.json",
        "/playground/theme.css",
        "/player",
    ] {
        assert!(!super::signs_answers_of(other), "{other}");
    }
}

#[test]
fn home_campaign_art_and_stream_injection_preserve_valid_json() {
    let home = json!({
        "backdrop": { "media": "home-hall-generated.png" },
        "campaigns": {
            "cards": [
                { "art": "campaign-ashen-citadel.webp", "title": "ignored.png" }
            ]
        }
    });
    assert_eq!(
        named(&home),
        ["campaign-ashen-citadel.webp", "home-hall-generated.png"]
    );
    let mut raw = br#"{"frame":1,"asset_revision":"a.b"}"#.to_vec();
    super::inject_media_links_field(&mut raw, "home-hall-generated.png=123.abc");
    let parsed: serde_json::Value = serde_json::from_slice(&raw).expect("valid json");
    assert_eq!(
        parsed.get("media_links").and_then(|v| v.as_str()),
        Some("home-hall-generated.png=123.abc")
    );
}

#[test]
fn media_links_debug_redacts_hmac_key() {
    let links = super::MediaLinks {
        secret: Some(zeroize::Zeroizing::new([0x42; 32])),
    };
    let rendered = format!("{links:?}");
    assert!(
        rendered.contains("[REDACTED]"),
        "Debug output must redact secret key: {rendered}"
    );
    assert!(
        !rendered.contains("66"),
        "Debug output must not leak raw HMAC key bytes: {rendered}"
    );
    let link = links.link("plate.png", 1_000).expect("signs link");
    assert_eq!(links.check("plate.png", &link, 1_000), Ok(()));
}
