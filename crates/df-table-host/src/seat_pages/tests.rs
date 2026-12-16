//! Unit and custody tests for `seat_pages` internals.

#[cfg(feature = "dev-surfaces")]
mod custody_tests {
    use std::sync::Arc;

    use axum::extract::State;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};
    use serde_json::Value;

    use df_playground::path::SEAT_KEY_HEADER;
    use df_playground::seat::wire::hex_digits;
    use df_table::identity::SeatId;

    use super::super::pages;
    use crate::engine::fence::{FenceUpdate, HoldKey};
    use crate::seat::book::{Book, Holder};
    use crate::seat::key::KeyHash;
    use crate::test_support::{STARTER_FILES, start};

    #[tokio::test]
    async fn withheld_seat_is_rejected_on_seat_pages() {
        let running = start(&STARTER_FILES).await;
        let state = &running.state;
        let phone = hex_digits(&[41; 32]);
        let key_hash = KeyHash::of(&phone);
        {
            let mut open = state.seats().open().await.expect("opens books");
            open.books().seat(&key_hash, 1, Holder::Guest, "Ada", 1);
            open.books()
                .bind_persona(1, Some("hero-1"))
                .expect("binds persona");
            open.save(Book::Seats).await.expect("saves seats");
        }
        let mut headers = HeaderMap::new();
        headers.insert(
            SEAT_KEY_HEADER,
            HeaderValue::from_str(&phone).expect("header"),
        );

        let engine = {
            let mut found = None;
            for _ in 0..1_000 {
                if let Ok(engine) = state.engine() {
                    found = Some(engine);
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            found.expect("dev engine runs")
        };
        let hold = HoldKey::SeatHeld {
            seat: SeatId::new(1),
        };
        engine
            .fence(FenceUpdate::Hold { hold })
            .await
            .expect("holds seat 1");

        let response = pages(State(Arc::clone(state)), headers.clone()).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("reads body");
        let json: Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(json["error"]["cause"]["error"], "withheld", "{json}");

        engine
            .fence(FenceUpdate::Clear { hold })
            .await
            .expect("clears hold");
        let after = pages(State(Arc::clone(state)), headers).await;
        assert_eq!(after.status(), StatusCode::OK);
    }
}

mod hero_slug_tests {
    use super::super::atlas::split_inspectable_label;
    use super::super::people::is_seated_hero;

    #[test]
    fn is_seated_hero_catches_hyphen_underscore_and_space_internal_slugs() {
        for slug in [
            "hero-3", "seat-3", "hero_3", "seat_3", "Hero 3", "Seat 2", "HERO_12",
        ] {
            assert!(
                is_seated_hero(&[], slug, None),
                "expected internal hero slug {slug:?} to be recognized"
            );
            assert!(
                is_seated_hero(&[], "unknown", Some(slug)),
                "expected display_name internal slug {slug:?} to be recognized"
            );
        }
        assert!(
            !is_seated_hero(&[], "sela_rook", Some("Sela Rook")),
            "regular NPC must not match"
        );
        assert!(
            !is_seated_hero(&[], "cinder_bard", Some("Hero of Oakhaven")),
            "space-separated non-numeric Hero title must not be misclassified"
        );
    }

    #[test]
    fn split_inspectable_label_extracts_concise_noun_phrase_from_room_sentences() {
        let (title, detail) = split_inspectable_label(
            "The registry has tall leaded windows, a worn oak counter, and a thick register.",
        );
        assert_eq!(title, "Tall leaded windows");
        assert_eq!(
            detail,
            "The registry has tall leaded windows, a worn oak counter, and a thick register."
        );

        let (title, detail) = split_inspectable_label("Worn oak counter: scarred with ink stains");
        assert_eq!(title, "Worn oak counter");
        assert_eq!(detail, "scarred with ink stains");

        let (title, _) =
            split_inspectable_label("There is a rusted iron grate bolted to the mossy flagstones.");
        assert_eq!(title, "Rusted iron grate bolted");
    }
}
