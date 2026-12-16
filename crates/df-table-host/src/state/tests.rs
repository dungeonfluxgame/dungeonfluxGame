use axum::http::{HeaderMap, HeaderName, HeaderValue};

use df_playground::path::SEAT_KEY_HEADER;
use df_playground::seat::wire::hex_digits;
use df_table::identity::SeatId;

use crate::engine::fence::{FenceUpdate, HoldKey};
use crate::seat::book::{Book, Holder};
use crate::seat::key::KeyHash;
use crate::state::DISPLAY_TOKEN_HEADER;
use crate::test_support::{STARTER_FILES, start};

#[tokio::test]
async fn held_host_seat_cannot_authorize_shared_display_stream() {
    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let host_phone = hex_digits(&[213_u8; 32]);
    let host_key = KeyHash::of(&host_phone);
    {
        let mut open = state.seats().open().await.expect("opens book");
        open.books().seat(&host_key, 1, Holder::Guest, "Host", 1);
        open.save(Book::Seats).await.expect("saves seats");
    }
    let _ = state.seats().take_host(1);

    let mut host_headers = HeaderMap::new();
    host_headers.insert(
        HeaderName::from_static(SEAT_KEY_HEADER),
        HeaderValue::from_str(&host_phone).expect("header"),
    );
    assert!(
        state.is_shared_display_authorized(&host_headers).await,
        "unheld host seat authorizes shared display"
    );

    let engine = state.engine().expect("dev engine runs");
    let hold = HoldKey::SeatHeld {
        seat: SeatId::new(1),
    };
    engine
        .fence(FenceUpdate::Hold { hold })
        .await
        .expect("holds host seat");
    assert!(
        !state.is_shared_display_authorized(&host_headers).await,
        "held host seat must NOT authorize shared display"
    );

    // Display token remains independent of seat holds.
    let mut display_headers = HeaderMap::new();
    display_headers.insert(
        HeaderName::from_static(DISPLAY_TOKEN_HEADER),
        HeaderValue::from_str(state.display_token()).expect("header"),
    );
    assert!(state.is_shared_display_authorized(&display_headers).await);

    engine
        .fence(FenceUpdate::Clear { hold })
        .await
        .expect("clears hold");
    assert!(
        state.is_shared_display_authorized(&host_headers).await,
        "unheld host seat regains shared display authorization"
    );
}

#[test]
fn tts_speed_scales_voiced_narration_fallback_dwell_cleanly() {
    use std::time::Duration;

    use crate::state::AppState;

    assert_eq!(
        AppState::scale_duration_for_tts_speed(Duration::from_secs(12), 1.2),
        Duration::from_secs(10)
    );
    assert_eq!(
        AppState::scale_duration_for_tts_speed(Duration::from_secs(12), 1.0),
        Duration::from_secs(12)
    );
    assert_eq!(
        AppState::scale_duration_for_tts_speed(Duration::from_secs(12), 0.7),
        Duration::from_secs(12)
    );
    assert_eq!(
        AppState::scale_duration_for_tts_speed(Duration::from_secs(12), f32::NAN),
        Duration::from_secs(12)
    );
    // Short clip (1 s audio + 5 s grace = 6 s): fallback 18 s shrinks to 15 s at 1.2x.
    assert_eq!(
        AppState::scaled_narration_dwell_for_clip(Duration::from_secs(18), Some(4_000), 1.2),
        Duration::from_secs(15)
    );
    // Long clip (20 s audio + 5 s grace = 25 s): audio floor still dominates fallback.
    assert_eq!(
        AppState::scaled_narration_dwell_for_clip(Duration::from_secs(12), Some(80_000), 1.2),
        Duration::from_secs(25)
    );
}
