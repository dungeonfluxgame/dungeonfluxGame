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
        "sets": [
            {"mood": "calm", "frames": ["expr-hero-1-calm-1.png", "expr-hero-1-calm-2.png"]}
        ],
        "scene": {
            "phone_image": {"set": {"media": "letter.png", "caption": "a.png"}},
            "music": {"set": {"media": "rain.ogg", "target": "both"}},
            "cues": [{"id": 1, "media": "door.wav", "text": "bell.wav"}]
        }
    });
    assert_eq!(
        named(&answer),
        [
            "door.wav",
            "expr-hero-1-calm-1.png",
            "expr-hero-1-calm-2.png",
            "head-7.png",
            "letter.png",
            "rain.ogg"
        ]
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

#[test]
fn locked_look_sheet_and_hero_pack_fields_are_extracted_while_ignoring_non_media_sheet_text() {
    let locked = json!({
        "outcome": "done",
        "value": {
            "kept": 1,
            "versions": [{"id": 1, "picture": "look-2-v1.png"}],
            "lock": {
                "hero": 2,
                "state": "locked",
                "portrait": "look-2-v1.png",
                "sheet": "ref-2.png"
            },
            "pack": {
                "sheet": {"state": "ready", "picture": "ref-2.png"},
                "headshot": {"state": "ready", "picture": "head-2.png"},
                "portrait": {"state": "ready", "picture": "portrait-2.png"},
                "ready": {"state": "ready", "picture": "ready-2.png"}
            },
            "pages": {
                "sheet": {"name": "not-a-link.png", "class": "fighter"}
            }
        }
    });
    let expected = [
        "head-2.png",
        "look-2-v1.png",
        "portrait-2.png",
        "ready-2.png",
        "ref-2.png",
    ];
    assert_eq!(named(&locked), expected);
    let mut streamed = super::extract_media_names(locked.to_string().as_bytes());
    streamed.sort();
    assert_eq!(streamed, expected);
}

#[tokio::test]
async fn newly_written_ref_sheet_is_signed_immediately_and_unsigned_refusal_logs_file() {
    use axum::extract::{Path as UrlPath, Query, State};
    use axum::http::{HeaderMap, Method, StatusCode};

    use crate::media_library::media_directory;
    use crate::test_support::{STARTER_FILES, start};

    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let media_dir = media_directory(state.playground().files());
    std::fs::create_dir_all(&media_dir).expect("creates media dir");
    std::fs::write(media_dir.join("look-2-v1.png"), b"png").expect("writes portrait");

    // Warm the directory cache BEFORE `ref-2.png` exists on disk.
    let before = json!({"value": {"lock": {"portrait": "look-2-v1.png", "sheet": null}}});
    let signed_before = super::sign_json_media_links(state, before.to_string().as_bytes(), false)
        .await
        .expect("signs portrait");
    assert!(signed_before.contains("look-2-v1.png="), "{signed_before}");

    // Store `ref-2.png` immediately after (within the 250ms fast TTL / same mtime tick).
    std::fs::write(media_dir.join("ref-2.png"), b"png").expect("writes ref sheet");
    let after = json!({
        "value": {
            "lock": {
                "hero": 2,
                "state": "locked",
                "portrait": "look-2-v1.png",
                "sheet": "ref-2.png"
            }
        }
    });
    let signed_after = super::sign_json_media_links(state, after.to_string().as_bytes(), false)
        .await
        .expect("signs portrait and newly stored ref-2.png");
    assert!(signed_after.contains("look-2-v1.png="), "{signed_after}");
    assert!(signed_after.contains("ref-2.png="), "{signed_after}");

    // Unsigned request for `ref-2.png` returns 404 and logs `file=ref-2.png`.
    let response = super::signed_media_file(
        State(std::sync::Arc::clone(state)),
        UrlPath("ref-2.png".to_owned()),
        Query(super::LinkQuery::default()),
        Method::GET,
        HeaderMap::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let log: Vec<String> = state
        .log()
        .newest(64)
        .iter()
        .map(|entry| entry.text.clone())
        .collect();
    assert!(
        log.iter()
            .any(|line| line == "HOST media_refused reason=unsigned file=ref-2.png"),
        "expected file=ref-2.png in HOST media_refused log: {log:?}"
    );
}

#[tokio::test]
async fn signed_media_link_permits_closed_width_and_webp_negotiation() {
    use axum::extract::{Path as UrlPath, Query, State};
    use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};

    use crate::media_library::media_directory;
    use crate::test_support::{STARTER_FILES, start};

    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let media_dir = media_directory(state.playground().files());
    std::fs::create_dir_all(&media_dir).expect("creates media dir");

    let mut png_bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut png_bytes, 512, 512);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    let pixels: Vec<u8> = (0..(512 * 512 * 3))
        .map(|index| ((index * 19) & 0xff) as u8)
        .collect();
    writer.write_image_data(&pixels).expect("png pixels");
    drop(writer);
    std::fs::write(media_dir.join("head-7.png"), &png_bytes).expect("writes head-7.png");

    let now = super::now_seconds();
    let link = state
        .media_links()
        .link("head-7.png", now)
        .expect("signs link");

    let mut headers = HeaderMap::new();
    headers.insert(header::ACCEPT, HeaderValue::from_static("image/webp"));
    let response = super::signed_media_file(
        State(std::sync::Arc::clone(state)),
        UrlPath("head-7.png".to_owned()),
        Query(super::LinkQuery {
            link: Some(link),
            w: Some("256".to_owned()),
            fmt: None,
        }),
        Method::GET,
        headers.clone(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/webp");
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, max-age=3600, immutable"
    );
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("reads body");
    let decoded = df_imagery::source_header(&bytes).expect("webp header");
    assert_eq!(decoded.dimensions.width_px(), 256);
    assert_eq!(decoded.dimensions.height_px(), 256);

    // Unsigned request with ?w=256 is still rejected with 404.
    let unsigned = super::signed_media_file(
        State(std::sync::Arc::clone(state)),
        UrlPath("head-7.png".to_owned()),
        Query(super::LinkQuery {
            link: None,
            w: Some("256".to_owned()),
            fmt: None,
        }),
        Method::GET,
        headers,
    )
    .await;
    assert_eq!(unsigned.status(), StatusCode::NOT_FOUND);
}
