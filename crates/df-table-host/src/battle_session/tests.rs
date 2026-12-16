use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::http::StatusCode;
use serde::Deserialize;

use df_battle_script::HeroBattleState;
use df_commerce::margin::ModelKind;

use crate::state::AppState;
use crate::world::atlas::{PlaceKind, WorldAtlas};
use crate::world::inventory::InventoryChange;

use super::aftermath::watch_battle_until_end;
use super::encounter::MAXIMUM_ENEMY_GROUP_COUNT;
use super::http::{http_post_json, parse_http_response};
use super::launch::{assign_seat_actors, humanize_level};
use super::lifecycle::{MIN_BATTLE_SEAT_SECRET_LEN, now_epoch_ms};
use super::sync::{hydrate_hero_sync, sync_battle_video_spend};
use super::visuals::{
    collect_hero_and_npc_visuals, derive_hero_weapon_loadout, upload_models_to_battle_host,
    upload_standees_to_battle_host,
};
use super::*;

#[test]
fn parses_host_port_and_humanizes_level() {
    assert_eq!(
        parse_http_host_port("http://127.0.0.1:7892").unwrap(),
        ("127.0.0.1".to_owned(), 7892)
    );
    assert_eq!(
        parse_http_host_port("http://localhost:7892/").unwrap(),
        ("localhost".to_owned(), 7892)
    );
    assert_eq!(
        parse_http_host_port("http://LOCALHOST").unwrap(),
        ("localhost".to_owned(), 80)
    );
    assert_eq!(
        parse_http_host_port("http://[::1]:7892").unwrap(),
        ("[::1]".to_owned(), 7892)
    );
    assert_eq!(
        parse_http_host_port("http://[::1]").unwrap(),
        ("[::1]".to_owned(), 80)
    );
    assert_eq!(
        parse_http_host_port("http://::1").unwrap(),
        ("[::1]".to_owned(), 80)
    );
    assert_eq!(
        humanize_level("bell_before_dusk_gate"),
        "Bell Before Dusk Gate"
    );
}

#[test]
fn rejects_non_loopback_and_crlf_battle_urls() {
    for bad in [
        "http://169.254.169.254/latest/meta-data/",
        "http://169.254.169.254:80",
        "http://evil.example:7892",
        "http://10.0.0.1:7892",
        "http://0.0.0.0:7892",
        "http://[::2]:7892",
        "http://127.0.0.1@evil.example:7892",
        "http://127.0.0.1:7892\r\nX-Injected: 1",
        "http://127.0.0.1:7892\nGET /admin HTTP/1.1",
        "http://127.0.0.1:7892 /evil",
        " http://127.0.0.1:7892",
        "https://127.0.0.1:7892",
        "http://127.0.0.1:0",
        "http://127.0.0.1:7892/extra",
    ] {
        assert!(
            matches!(
                parse_http_host_port(bad),
                Err(BattleSessionError::InvalidUrl(_))
            ),
            "expected InvalidUrl for {bad:?}"
        );
        assert_eq!(
            resolve_battle_url(Some(bad)),
            DEFAULT_BATTLE_URL,
            "resolve_battle_url must ignore {bad:?}"
        );
    }
}

#[tokio::test]
async fn launch_battle_rejects_non_loopback_and_crlf_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
    let log = Arc::new(crate::event_log::EventLog::default());
    let state = Arc::new(AppState::new(
        df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
            df_table::testkit::MARKER_KIND,
        ])),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));
    for bad in [
        "http://169.254.169.254:80",
        "http://127.0.0.1:7892\r\nEvil: 1",
    ] {
        let err = launch_battle(
            &state,
            LaunchBattleRequest {
                level: "church".to_owned(),
                title: None,
                encounter_id: None,
                battle_url: Some(bad.to_owned()),
                preset: None,
            },
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, BattleSessionError::InvalidUrl(_)),
            "expected InvalidUrl for {bad:?}, got {err:?}"
        );
    }
}

#[test]
fn assigns_seats_to_hero_actors_in_order() {
    let actors = vec!["brannoch".to_owned(), "mira".to_owned()];
    let map = assign_seat_actors(&[1, 2, 3], &actors);
    assert_eq!(map.get(&1).map(String::as_str), Some("brannoch"));
    assert_eq!(map.get(&2).map(String::as_str), Some("mira"));
    assert_eq!(map.get(&3).map(String::as_str), Some("brannoch"));
}

#[test]
fn decodes_plain_and_chunked_http_responses() {
    let plain = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
    assert_eq!(parse_http_response(plain).unwrap(), (200, "{}".to_owned()));
    let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n";
    assert_eq!(
        parse_http_response(chunked).unwrap(),
        (200, "{}".to_owned())
    );
}

#[test]
fn battle_seat_grant_mints_and_verifies_hmac_and_rejects_tamper_or_expiry() {
    let session = BattleSession::new();
    assert!(
        session.seat_secret().len() >= MIN_BATTLE_SEAT_SECRET_LEN,
        "generated or configured secret must be >= 16 bytes"
    );

    let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let token = mint_battle_seat_grant(secret, 2, "hero-brannoch", "church", 50_000).unwrap();
    assert!(token.starts_with("v2.2.hero-brannoch.church.50000."));

    // Valid before and at expiration.
    assert_eq!(
        verify_battle_seat_grant(secret, &token, 49_999),
        Some((2, "hero-brannoch".to_owned(), "church".to_owned()))
    );
    assert_eq!(
        verify_battle_seat_grant(secret, &token, 50_000),
        Some((2, "hero-brannoch".to_owned(), "church".to_owned()))
    );
    // Expired after exp_ms.
    assert_eq!(verify_battle_seat_grant(secret, &token, 50_001), None);
    // Wrong secret rejected.
    assert_eq!(
        verify_battle_seat_grant("ffffffffffffffffffffffffffffffff", &token, 40_000),
        None
    );
    // Tampered hero or tampered level rejected.
    let tampered = token.replace("hero-brannoch", "hero-mira");
    assert_eq!(verify_battle_seat_grant(secret, &tampered, 40_000), None);
    let tampered_level = token.replace("church", "crypt");
    assert_eq!(
        verify_battle_seat_grant(secret, &tampered_level, 40_000),
        None
    );
    // Legacy v1 tokens are rejected (no downgrade).
    assert_eq!(
        verify_battle_seat_grant(secret, "v1.2.hero-brannoch.50000.0000", 40_000),
        None
    );
    // Invalid hero/level with dot or wildcard level on player hero rejected at mint.
    assert_eq!(
        mint_battle_seat_grant(secret, 1, "bad.hero", "church", 50_000),
        None
    );
    assert_eq!(
        mint_battle_seat_grant(secret, 1, "hero-1", "bad.level", 50_000),
        None
    );
    assert_eq!(
        mint_battle_seat_grant(secret, 1, "hero-1", BATTLE_LEVEL_WILDCARD, 50_000),
        None
    );
    // Role grants: `*host` requires a real seat (>= 1), `*display` permits seat 0 or seated.
    let host_token =
        mint_battle_seat_grant(secret, 1, BATTLE_ROLE_HOST, BATTLE_LEVEL_WILDCARD, 50_000).unwrap();
    assert_eq!(
        verify_battle_seat_grant(secret, &host_token, 40_000),
        Some((
            1,
            BATTLE_ROLE_HOST.to_owned(),
            BATTLE_LEVEL_WILDCARD.to_owned()
        ))
    );
    assert_eq!(
        mint_battle_seat_grant(secret, 0, BATTLE_ROLE_HOST, "church", 50_000),
        None
    );
    assert_eq!(
        mint_battle_seat_grant(secret, 0, "hero-1", "church", 50_000),
        None
    );

    let display_tv =
        mint_battle_seat_grant(secret, 0, BATTLE_ROLE_DISPLAY, "church", 50_000).unwrap();
    assert_eq!(
        verify_battle_seat_grant(secret, &display_tv, 40_000),
        Some((0, BATTLE_ROLE_DISPLAY.to_owned(), "church".to_owned()))
    );
    let display_seat = mint_battle_seat_grant(
        secret,
        2,
        BATTLE_ROLE_DISPLAY,
        BATTLE_LEVEL_WILDCARD,
        50_000,
    )
    .unwrap();
    assert_eq!(
        verify_battle_seat_grant(secret, &display_seat, 40_000),
        Some((
            2,
            BATTLE_ROLE_DISPLAY.to_owned(),
            BATTLE_LEVEL_WILDCARD.to_owned()
        ))
    );
    let seat_role = mint_battle_seat_grant(secret, 2, BATTLE_ROLE_SEAT, "church", 50_000).unwrap();
    assert_eq!(
        verify_battle_seat_grant(secret, &seat_role, 40_000),
        Some((2, BATTLE_ROLE_SEAT.to_owned(), "church".to_owned()))
    );
    assert_eq!(
        mint_battle_seat_grant(secret, 0, BATTLE_ROLE_SEAT, "church", 50_000),
        None
    );

    // BattleSession::mint_seat_grant never mints wildcard grants when idle; once active,
    // every grant is strictly bound to active.battle.level.
    let session = BattleSession::new();
    assert_eq!(
        session.mint_seat_grant(0, BATTLE_ROLE_DISPLAY, 60_000),
        None
    );
    assert_eq!(session.mint_seat_grant(1, BATTLE_ROLE_HOST, 60_000), None);
    assert_eq!(session.mint_seat_grant(2, BATTLE_ROLE_SEAT, 60_000), None);
    assert_eq!(session.mint_seat_grant(2, "hero-1", 60_000), None);

    session.set_test_active_level_url(
        "crypt",
        DEFAULT_BATTLE_URL.to_owned(),
        BTreeMap::from([(2, "hero-1".to_owned())]),
    );
    let minted = session
        .mint_seat_grant(0, BATTLE_ROLE_DISPLAY, 60_000)
        .expect("active session mints display grant");
    let parsed = verify_battle_seat_grant(session.seat_secret(), &minted, 0).expect("valid grant");
    assert_eq!(
        parsed,
        (0, BATTLE_ROLE_DISPLAY.to_owned(), "crypt".to_owned())
    );
}

#[tokio::test]
async fn launch_battle_syncs_vitals_and_bag_into_reset_and_writes_post_battle_deltas_back() {
    use axum::routing::{get, post};
    use df_rules::hero::{HeroVitals, SpellSlots};
    use df_rules::roll::DieSize;
    use tokio::net::TcpListener;

    let dir = tempfile::tempdir().unwrap();
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
    let log = Arc::new(crate::event_log::EventLog::default());
    let app = Arc::new(AppState::new(
        df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
            df_table::testkit::MARKER_KIND,
        ])),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));

    // Seed hero-1 tabletop vitals (24/35 HP, 2/3 L1 slots, Exhaustion 1, concentrating on
    // bless) and tabletop inventory (18 arrows + 1x 300gp diamonds).
    let initial_vitals = HeroVitals {
        max_hp: 35,
        current_hp: 24,
        temp_hp: 4,
        hit_die: DieSize::D8,
        hit_dice_max: 4,
        hit_dice_left: 4,
        constitution: 2,
        features: Vec::new(),
        spell_slots: vec![SpellSlots {
            level: 1,
            left: 2,
            maximum: 3,
        }],
        recovery_levels: 0,
        pact_magic: false,
        concentrating_on: Some("bless".to_owned()),
        exhaustion: 1,
        conditions: Vec::new(),
        last_long_rest_game_secs: None,
    };
    crate::creation::restore_vitals(&app, 1, initial_vitals.clone())
        .await
        .expect("restore vitals");
    crate::world::inventory::routes::reset_owner(
        &app,
        "hero-1",
        crate::world::inventory::OwnerKind::Character,
        |_| true,
    )
    .await
    .expect("create hero-1 inventory");
    crate::world::inventory::change_own(
        &app,
        "hero-1",
        InventoryChange::Add {
            item: "arrows".to_owned(),
            count: 18,
            name: Some("Arrows".to_owned()),
            look: Some("Fletched arrows.".to_owned()),
            usage: Some(crate::world::inventory::ItemUse::Consumed),
            price_cp: Some(5),
            why: "test setup".to_owned(),
        },
        (None, None),
    )
    .expect("add arrows");
    crate::world::inventory::change_own(
        &app,
        "hero-1",
        InventoryChange::Add {
            item: "diamonds-300gp".to_owned(),
            count: 1,
            name: Some("Diamonds".to_owned()),
            look: Some("300 gp diamonds for Revivify.".to_owned()),
            usage: Some(crate::world::inventory::ItemUse::Consumed),
            price_cp: Some(30_000),
            why: "test setup".to_owned(),
        },
        (None, None),
    )
    .expect("add diamonds");

    // Hydrate hero-1 into HeroBattleState and verify all tabletop fields carried in.
    let (hydrated, tracked) = hydrate_hero_sync(&app, "hero-1")
        .await
        .expect("hydrate hero-1");
    assert_eq!(hydrated.hp, 24);
    assert_eq!(hydrated.max_hp, 35);
    assert_eq!(hydrated.temp_hp, 4);
    assert_eq!(hydrated.spell_slots.get(&1), Some(&2));
    assert_eq!(hydrated.ammunition.get("arrow"), Some(&18));
    assert_eq!(hydrated.exhaustion, 1);
    assert_eq!(hydrated.concentration.as_deref(), Some("bless"));
    assert_eq!(
        hydrated
            .material_components
            .as_ref()
            .and_then(|m| m.get("diamonds")),
        Some(&300)
    );

    // Spin up a lightweight loopback mock df-battle server that records POST /dev/battle/reset
    // and immediately reports phase="ended" with post-battle hero_states on GET.
    let captured_reset: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
    let captured_for_route = Arc::clone(&captured_reset);
    let post_battle_state = HeroBattleState {
        hero_id: "hero-1".to_owned(),
        hp: 11,
        max_hp: 35,
        temp_hp: 0,
        spell_slots: BTreeMap::from([(1, 1)]),
        pact_slots_left: None,
        ammunition: BTreeMap::from([("arrow".to_owned(), 13)]),
        exhaustion: 2,
        concentration: None,
        material_components: Some(BTreeMap::new()),
    };
    let post_for_route = post_battle_state.clone();
    let mock_router = axum::Router::new()
        .route(
            "/battle/levels.json",
            get(|| async { Json(serde_json::json!({ "levels": [{ "id": "church" }] })) }),
        )
        .route(
            "/dev/battle/reset",
            post(move |Json(body): Json<serde_json::Value>| {
                let slot = Arc::clone(&captured_for_route);
                async move {
                    *slot.lock().unwrap() = Some(body);
                    Json(serde_json::json!({
                        "levels": ["church"],
                        "paused": false,
                        "errors": []
                    }))
                }
            }),
        )
        .route(
            "/battle/state/church",
            get(|| async {
                Json(serde_json::json!({
                    "round": 3,
                    "phase": "ended",
                    "winner": "heroes",
                    "combatants": [{
                        "id": "hero-1",
                        "name": "Hero",
                        "side": "heroes",
                        "hit_points": 11,
                        "maximum": 35
                    }]
                }))
            }),
        )
        .route(
            "/dev/battle/hero-states/church",
            get(move || {
                let st = post_for_route.clone();
                async move {
                    Json(serde_json::json!({
                        "level": "church",
                        "phase": "ended",
                        "winner": "heroes",
                        "round": 3,
                        "hero_states": [st]
                    }))
                }
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });
    let base_url = format!("http://{addr}");

    // Verify POST /dev/battle/reset carries hero_states JSON cleanly.
    let reset_bytes = serde_json::to_vec(&serde_json::json!({
        "hero_states": [hydrated]
    }))
    .unwrap();
    let (st, _) = http_post_json(&base_url, "/dev/battle/reset?level=church", &reset_bytes)
        .await
        .unwrap();
    assert_eq!(st, 200);
    let recorded = captured_reset
        .lock()
        .unwrap()
        .clone()
        .expect("reset payload captured");
    assert_eq!(recorded["hero_states"][0]["hp"], 24);
    assert_eq!(recorded["hero_states"][0]["ammunition"]["arrow"], 18);

    // Drive watch_battle_until_end directly with our tracked hero and verify write-back.
    watch_battle_until_end(
        Arc::clone(&app),
        base_url,
        "church".to_owned(),
        None,
        vec![tracked],
        Arc::new(Mutex::new(BTreeSet::new())),
    )
    .await;
    server.abort();

    let after_vitals = crate::creation::hero_vitals(&app, 1)
        .await
        .expect("read vitals")
        .expect("vitals present");
    assert_eq!(after_vitals.current_hp, 11, "post-battle HP written back");
    assert_eq!(after_vitals.temp_hp, 0, "post-battle temp HP written back");
    assert_eq!(
        after_vitals.spell_slots[0].left, 1,
        "post-battle spent spell slot written back"
    );
    assert_eq!(
        after_vitals.exhaustion, 2,
        "post-battle Exhaustion written back"
    );
    assert_eq!(
        after_vitals.concentrating_on, None,
        "post-battle Concentration drop written back"
    );

    let after_items = crate::world::inventory::inventory_of(&app, "hero-1");
    let arrows_left = after_items
        .iter()
        .find(|i| i.id == "arrows")
        .map_or(0, |i| i.count);
    let diamonds_left = after_items
        .iter()
        .find(|i| i.id == "diamonds-300gp")
        .map_or(0, |i| i.count);
    assert_eq!(arrows_left, 13, "5 fired arrows deducted from tabletop bag");
    assert_eq!(
        diamonds_left, 0,
        "consumed 300gp diamonds deducted from tabletop bag"
    );
}

#[tokio::test]
async fn sync_battle_video_spend_bills_primary_and_fallback_video_idempotently() {
    use axum::http::HeaderMap;
    use axum::routing::get;
    use tokio::net::TcpListener;

    let dir = tempfile::tempdir().unwrap();
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
    let log = Arc::new(crate::event_log::EventLog::default());
    let app = Arc::new(AppState::new(
        df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
            df_table::testkit::MARKER_KIND,
        ])),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));
    app.spend().set_enforced(true);
    app.spend().set_account_balance("seat-1", 10_000_000);
    app.spend()
        .contribute("seat-1", 500)
        .expect("fund $5.00 session pool");

    let expected_secret = app.battle_session().seat_secret().to_owned();
    let mock_router = axum::Router::new().route(
        "/battle/spend/church",
        get(move |headers: HeaderMap| {
            let secret = expected_secret.clone();
            async move {
                let token = headers
                    .get(BATTLE_SEAT_GRANT_HEADER)
                    .and_then(|v| v.to_str().ok())
                    .expect("host seat grant header required");
                let parsed = verify_battle_seat_grant(&secret, token, now_epoch_ms())
                    .expect("valid signed host grant");
                assert_eq!(parsed.1, BATTLE_ROLE_HOST);
                assert_eq!(parsed.2, "church");
                Json(serde_json::json!({
                    "level": "church",
                    "records": [
                        {
                            "id": 1,
                            "level": "church",
                            "clip": "a".repeat(64),
                            "tier": "good",
                            "provider": "fal",
                            "model": "alibaba/happy-wan/reference-to-video",
                            "resolution_height_px": 480,
                            "duration_seconds": 4,
                            "supplier_micro_usd": 200_000,
                            "margin_bps": 2_000,
                            "margin_micro_usd": 40_000,
                            "billed_micro_usd": 240_000,
                            "timestamp_ms": 1_000
                        },
                        {
                            "id": 2,
                            "level": "church",
                            "clip": "b".repeat(64),
                            "tier": "backup",
                            "provider": "fal",
                            "model": "alibaba/wan-3.0/reference-to-video",
                            "fallback_from": "bytedance/seedance-2.5/reference-to-video",
                            "resolution_height_px": 480,
                            "duration_seconds": 4,
                            "supplier_micro_usd": 200_000,
                            "margin_bps": 2_000,
                            "margin_micro_usd": 40_000,
                            "billed_micro_usd": 240_000,
                            "timestamp_ms": 2_000
                        },
                        {
                            "id": 3,
                            "level": "church",
                            "clip": "c".repeat(64),
                            "tier": "good",
                            "provider": "fake",
                            "model": "fixture",
                            "resolution_height_px": 480,
                            "duration_seconds": 4,
                            "supplier_micro_usd": 0,
                            "margin_bps": 2_000,
                            "margin_micro_usd": 0,
                            "billed_micro_usd": 0,
                            "timestamp_ms": 3_000
                        }
                    ]
                }))
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });
    let base_url = format!("http://{addr}");

    let mut billed_ids = BTreeSet::new();
    let first = sync_battle_video_spend(&app, &base_url, "church", &mut billed_ids).await;
    assert_eq!(first, 2, "two paid video records billed, zero-cost skipped");
    assert_eq!(app.spend().pool_balance_micro_usd(), 4_520_000);

    let snap = app.spend().snapshot();
    assert_eq!(snap.entries.len(), 2);
    assert_eq!(snap.entries[0].kind, ModelKind::Video);
    assert_eq!(
        snap.entries[0].model,
        "alibaba/happy-wan/reference-to-video"
    );
    assert_eq!(snap.entries[0].billed_micro_usd, 240_000);
    assert_eq!(snap.entries[1].kind, ModelKind::Video);
    assert_eq!(snap.entries[1].model, "alibaba/wan-3.0/reference-to-video");
    assert_eq!(snap.entries[1].billed_micro_usd, 240_000);

    // Second sync with the same billed_ids is strictly idempotent.
    let second = sync_battle_video_spend(&app, &base_url, "church", &mut billed_ids).await;
    assert_eq!(
        second, 0,
        "already-billed video records are never double-charged"
    );
    assert_eq!(app.spend().pool_balance_micro_usd(), 4_520_000);

    server.abort();
}

#[tokio::test]
async fn battle_spend_sync_bills_text_tts_music_video_pushes_pool_and_flushes_on_finish() {
    use axum::http::HeaderMap;
    use axum::routing::{get, post};
    use tokio::net::TcpListener;

    let dir = tempfile::tempdir().unwrap();
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
    let log = Arc::new(crate::event_log::EventLog::default());
    let app = Arc::new(AppState::new(
        df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
            df_table::testkit::MARKER_KIND,
        ])),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));
    app.spend().set_enforced(true);
    app.spend().set_profit_margin_bps(2_500).unwrap(); // 25% dynamic margin
    app.spend().set_account_balance("seat-1", 10_000_000);
    app.spend().contribute("seat-1", 500).unwrap(); // $5.00 = 5_000_000 micro-USD

    let pushed_budgets: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let pushed_sink = Arc::clone(&pushed_budgets);
    let mock_router = axum::Router::new()
        .route(
            "/battle/spend/church",
            get(|| async {
                Json(serde_json::json!({
                    "level": "church",
                    "pending_count": 0,
                    "records": [
                        {
                            "id": 10,
                            "kind": "text",
                            "tier": "narration",
                            "provider": "responses",
                            "model": "gpt-6-luna",
                            "supplier_micro_usd": 10_000
                        },
                        {
                            "id": 11,
                            "kind": "tts",
                            "tier": "narration",
                            "provider": "speech",
                            "model": "eleven_flash_v2_5",
                            "supplier_micro_usd": 20_000
                        },
                        {
                            "id": 12,
                            "kind": "music",
                            "tier": "combat",
                            "provider": "elevenlabs",
                            "model": "music_v2",
                            "supplier_micro_usd": 100_000
                        },
                        {
                            "id": 13,
                            "kind": "video",
                            "tier": "good",
                            "provider": "fal",
                            "model": "alibaba/happy-wan/reference-to-video",
                            "supplier_micro_usd": 200_000
                        }
                    ]
                }))
            }),
        )
        .route(
            "/battle/pool/church",
            post(
                move |_headers: HeaderMap, Json(body): Json<serde_json::Value>| {
                    let pushed_sink = Arc::clone(&pushed_sink);
                    async move {
                        pushed_sink.lock().unwrap().push(body);
                        StatusCode::NO_CONTENT
                    }
                },
            ),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });
    let base_url = format!("http://{addr}");

    // Install an active battle session and call finish_battle -> must flush ALL 4 kinds!
    app.battle_session()
        .set_test_active_level_url("church", base_url, BTreeMap::new());
    let _ = finish_battle(&app, None).await;

    // Total supplier = 330_000; at 25% dynamic margin = 412_500 billed.
    let snap = app.spend().snapshot();
    assert_eq!(snap.entries.len(), 4);
    assert_eq!(snap.entries[0].kind, ModelKind::Text);
    assert_eq!(snap.entries[1].kind, ModelKind::Tts);
    assert_eq!(snap.entries[2].kind, ModelKind::Music);
    assert_eq!(snap.entries[3].kind, ModelKind::Video);
    assert_eq!(snap.total_supplier_micro_usd, 330_000);
    assert_eq!(snap.total_billed_micro_usd, 412_500);
    assert_eq!(snap.pool_balance_micro_usd, 5_000_000 - 412_500);

    // Verify POST /battle/pool/church received updated balance, enforcement, margin & sync id.
    let pushed = pushed_budgets.lock().unwrap();
    assert_eq!(pushed.len(), 1);
    assert_eq!(pushed[0]["enforced"], true);
    assert_eq!(pushed[0]["available_micro_usd"], 5_000_000 - 412_500);
    assert_eq!(pushed[0]["profit_margin_bps"], 2_500);
    assert_eq!(pushed[0]["synced_through_id"], 13);

    server.abort();
}

#[tokio::test]
async fn launch_battle_uses_host_grant_launch_route_with_preset_and_records_chronicle_beat() {
    use axum::http::HeaderMap;
    use axum::routing::{get, post};
    use tokio::net::TcpListener;

    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    let fixtures = assets.join("fixtures");
    std::fs::create_dir_all(&fixtures).unwrap();
    std::fs::write(
        fixtures.join("table.json"),
        concat!(
            r#"{"name":"T","tv":{"place":"P","status":{"kind":"ok"},"elements":[]},"#,
            r#""phone":{"hero":"H","status":{"kind":"ok"}}}"#,
        ),
    )
    .unwrap();
    let files = crate::playground::PlaygroundFiles::new(assets, dir.path().join("pkg"));
    let log = Arc::new(crate::event_log::EventLog::default());
    let app = Arc::new(AppState::new(
        df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
            df_table::testkit::MARKER_KIND,
        ])),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));
    crate::playground::reconcile_fixtures(&app).expect("reconcile fixtures");

    let secret = app.battle_session().seat_secret().to_owned();
    let launch_secret = secret.clone();
    let state_secret = secret.clone();
    let captured_launch: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
    let captured_slot = Arc::clone(&captured_launch);

    let mock_router = axum::Router::new()
        .route(
            "/battle/levels.json",
            get(|| async { Json(serde_json::json!({ "levels": [{ "id": "34eb266d" }] })) }),
        )
        .route(
            "/battle/launch/34eb266d",
            post(
                move |headers: HeaderMap, Json(body): Json<serde_json::Value>| {
                    let secret = launch_secret.clone();
                    let slot = Arc::clone(&captured_slot);
                    async move {
                        let token = headers
                            .get(BATTLE_SEAT_GRANT_HEADER)
                            .and_then(|v| v.to_str().ok())
                            .expect("host grant required on /battle/launch");
                        let parsed = verify_battle_seat_grant(&secret, token, now_epoch_ms())
                            .expect("valid host grant");
                        assert_eq!(parsed.1, BATTLE_ROLE_HOST);
                        assert_eq!(parsed.2, "34eb266d");
                        *slot.lock().unwrap() = Some(body);
                        Json(serde_json::json!({ "ok": true }))
                    }
                },
            ),
        )
        .route(
            "/battle/state/34eb266d",
            get(move |headers: HeaderMap| {
                let secret = state_secret.clone();
                async move {
                    let token = headers
                        .get(BATTLE_SEAT_GRANT_HEADER)
                        .and_then(|v| v.to_str().ok())
                        .expect("host grant required on /battle/state");
                    let parsed = verify_battle_seat_grant(&secret, token, now_epoch_ms())
                        .expect("valid host grant");
                    assert_eq!(parsed.1, BATTLE_ROLE_HOST);
                    assert_eq!(parsed.2, "34eb266d");
                    Json(serde_json::json!({
                        "round": 2,
                        "phase": "ended",
                        "winner": "heroes",
                        "combatants": [{
                            "id": "hero-1",
                            "name": "Brannoch",
                            "side": "heroes",
                            "hit_points": 19,
                            "maximum": 28
                        }]
                    }))
                }
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });
    let base_url = format!("http://{addr}");

    let status = launch_battle(
        &app,
        LaunchBattleRequest {
            level: "34eb266d".to_owned(),
            title: Some("Ambush at the Toll House".to_owned()),
            encounter_id: None,
            battle_url: Some(base_url.clone()),
            preset: Some("bandit_captain".to_owned()),
        },
    )
    .await
    .expect("launch_battle succeeds via /battle/launch");
    assert!(status.active);
    let recorded = captured_launch
        .lock()
        .unwrap()
        .clone()
        .expect("launch payload captured");
    assert_eq!(recorded["preset"], "bandit_captain");

    // Wait briefly for watcher to observe phase="ended" and append the chronicle beat.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if !app.battle_session().status().active {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "watcher did not settle ended battle in time"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let heard = app.seats().talk().snapshot_heard();
    assert!(
        heard.iter().any(|line| {
            line.text.contains("Victory!")
                && line.text.contains("2 rounds")
                && line.text.contains("Brannoch 19/28 HP")
        }),
        "expected battle chronicle beat in story transcript, got: {heard:?}"
    );

    server.abort();
}

#[test]
fn resolve_quick_battle_request_maps_scene_aliases_and_defaults_cleanly() {
    let default_req = resolve_quick_battle_request(None, None, None);
    assert_eq!(default_req.level, CHURCH_LEVEL_ID);
    assert_eq!(default_req.preset.as_deref(), Some(DEFAULT_BATTLE_PRESET));
    assert_eq!(default_req.title.as_deref(), Some(DEFAULT_BATTLE_TITLE));

    let barn_req = resolve_quick_battle_request(Some("barn"), Some("wolves"), Some("Barn Ambush"));
    assert_eq!(barn_req.level, BARN_LEVEL_ID);
    assert_eq!(barn_req.preset.as_deref(), Some("wolves"));
    assert_eq!(barn_req.title.as_deref(), Some("Barn Ambush"));

    let explicit_req = resolve_quick_battle_request(Some("custom_arena"), Some("  "), None);
    assert_eq!(explicit_req.level, "custom_arena");
    assert_eq!(explicit_req.preset.as_deref(), Some(DEFAULT_BATTLE_PRESET));
    assert_eq!(explicit_req.title.as_deref(), Some(DEFAULT_BATTLE_TITLE));
}

#[tokio::test]
async fn launch_quick_battle_rejects_duplicate_when_active() {
    let dir = tempfile::tempdir().unwrap();
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
    let log = Arc::new(crate::event_log::EventLog::default());
    let app = Arc::new(AppState::new(
        df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
            df_table::testkit::MARKER_KIND,
        ])),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));
    app.battle_session().set_test_active(BTreeMap::new());
    assert!(app.battle_session().is_active_or_launching());

    let err = launch_quick_battle(&app, None, None, None, Some("Brannoch rolls Initiative!"))
        .await
        .expect_err("duplicate battle launch must fail");
    assert_eq!(err, BattleSessionError::AlreadyActive);
}

#[tokio::test]
async fn launch_battle_sends_claimed_heroes_for_all_seated_heroes() {
    use axum::routing::{get, post};
    use df_table::creation::{CreationTable, HeroStart};
    use df_table::identity::SeatId;
    use df_table::machine::{CarryItem, Entry};
    use tokio::net::TcpListener;

    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    let fixtures = assets.join("fixtures");
    std::fs::create_dir_all(&fixtures).unwrap();
    std::fs::write(
        fixtures.join("table.json"),
        concat!(
            r#"{"name":"T","tv":{"place":"P","status":{"kind":"ok"},"elements":[]},"#,
            r#""phone":{"hero":"H","status":{"kind":"ok"}}}"#,
        ),
    )
    .unwrap();
    let files = crate::playground::PlaygroundFiles::new(assets, dir.path().join("pkg"));
    let log = Arc::new(crate::event_log::EventLog::default());
    let app = Arc::new(AppState::new(
        df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
            df_table::testkit::MARKER_KIND,
        ])),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));
    crate::playground::reconcile_fixtures(&app).expect("reconcile fixtures");

    // Seat two players with locked heroes and complete derived sheets.
    let (hero1_id, hero2_id) = {
        let mut open = app.seats().open().await.expect("open seat books");
        let key1 = crate::seat::key::KeyHash::of("seat-1-key");
        let key2 = crate::seat::key::KeyHash::of("seat-2-key");
        let books = open.books();
        books.seat(&key1, 1, crate::seat::book::Holder::Guest, "P1", 100);
        books.seat(&key2, 2, crate::seat::book::Holder::Guest, "P2", 100);
        let h1 = books
            .add_hero(1, "Bram Ironheart", "human", "fighter")
            .expect("add hero 1");
        let h2 = books
            .add_hero(2, "Silvain", "elf", "ranger")
            .expect("add hero 2");
        books.choose_hero(&key1, h1.id).expect("choose hero 1");
        books.choose_hero(&key2, h2.id).expect("choose hero 2");
        books.lock_hero(h1.id, None, None).expect("lock hero 1");
        books.lock_hero(h2.id, None, None).expect("lock hero 2");
        open.save(crate::seat::book::Book::Seats)
            .await
            .expect("save seats");
        open.save(crate::seat::book::Book::Heroes)
            .await
            .expect("save heroes");
        (h1.id, h2.id)
    };
    let mut table = CreationTable::enter(&Entry::carrying(vec![
        CarryItem::Seat(SeatId::new(1)),
        CarryItem::Seat(SeatId::new(2)),
    ]))
    .expect("enter creation");
    let rules = crate::creation::HeroRules;
    table
        .begin(
            SeatId::new(1),
            HeroStart {
                hero: hero1_id,
                name: "Bram Ironheart".to_owned(),
                species: "human".to_owned(),
                class: "fighter".to_owned(),
                portrait: None,
                public_story: Vec::new(),
            },
            &rules,
        )
        .expect("begin seat 1");
    table
        .begin(
            SeatId::new(2),
            HeroStart {
                hero: hero2_id,
                name: "Silvain".to_owned(),
                species: "elf".to_owned(),
                class: "ranger".to_owned(),
                portrait: None,
                public_story: Vec::new(),
            },
            &rules,
        )
        .expect("begin seat 2");
    let mut pick = |_count: usize| 0;
    table
        .surprise(SeatId::new(1), &rules, &mut pick)
        .expect("surprise seat 1");
    table
        .surprise(SeatId::new(2), &rules, &mut pick)
        .expect("surprise seat 2");
    table.set_catalog(df_rules::srd::ruleset().identity().to_string());
    std::fs::create_dir_all(app.players_dir()).expect("players dir");
    std::fs::write(
        app.players_dir().join("creation.json"),
        serde_json::to_vec_pretty(&table).expect("serialize creation table"),
    )
    .expect("write creation.json");

    let expected_h1 = format!("hero-{hero1_id}");
    let expected_h2 = format!("hero-{hero2_id}");
    let captured_launch: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
    let captured_slot = Arc::clone(&captured_launch);
    let state_h1 = expected_h1.clone();
    let state_h2 = expected_h2.clone();

    let mock_router = axum::Router::new()
        .route(
            "/battle/levels.json",
            get(|| async { Json(serde_json::json!({ "levels": [{ "id": "34eb266d" }] })) }),
        )
        .route(
            "/battle/launch/34eb266d",
            post(move |Json(body): Json<serde_json::Value>| {
                let slot = Arc::clone(&captured_slot);
                async move {
                    *slot.lock().unwrap() = Some(body);
                    Json(serde_json::json!({ "levels": ["34eb266d"], "errors": [] }))
                }
            }),
        )
        .route(
            "/battle/state/34eb266d",
            get(move || {
                let h1 = state_h1.clone();
                let h2 = state_h2.clone();
                async move {
                    Json(serde_json::json!({
                        "round": 1,
                        "phase": "running",
                        "combatants": [
                            {
                                "id": h1,
                                "name": "Bram Ironheart",
                                "side": "heroes",
                                "hit_points": 12,
                                "maximum": 12
                            },
                            {
                                "id": h2,
                                "name": "Silvain",
                                "side": "heroes",
                                "hit_points": 11,
                                "maximum": 11
                            }
                        ]
                    }))
                }
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });
    let base_url = format!("http://{addr}");

    let status = launch_battle(
        &app,
        LaunchBattleRequest {
            level: "34eb266d".to_owned(),
            title: Some("Church Skirmish".to_owned()),
            encounter_id: None,
            battle_url: Some(base_url),
            preset: Some("bandit_captain".to_owned()),
        },
    )
    .await
    .expect("launch_battle succeeds");
    assert!(status.active);
    assert_eq!(status.seat_actors.get(&1), Some(&expected_h1));
    assert_eq!(status.seat_actors.get(&2), Some(&expected_h2));

    let recorded = captured_launch
        .lock()
        .unwrap()
        .clone()
        .expect("launch payload captured");
    assert_eq!(
        recorded["claimed_heroes"],
        serde_json::json!([expected_h1, expected_h2]),
        "launch_battle must pre-claim every seated hero id"
    );
    assert_eq!(
        recorded["party"].as_array().map(Vec::len),
        Some(2),
        "launch_battle sends both seated hero sheets"
    );

    let _ = finish_battle(&app, None).await;
    server.abort();
}

#[test]
fn encounter_spec_validation_enforces_closed_srd_catalog_and_clamps_counts() {
    let valid = EncounterSpec {
        title: "  Skirmish at the Lantern Inn  ".to_owned(),
        setting_archetype: SettingArchetype::TavernInterior,
        lighting: EncounterLighting::Dim,
        surprise: EncounterSurprise::EnemiesSurprised,
        enemies: vec![
            EncounterEnemySpec {
                name: "Orrin Pike".to_owned(),
                srd_statblock_id: "BANDIT_CAPTAIN".to_owned(),
                count: 1,
                starting_zone: Some("frontline".to_owned()),
            },
            EncounterEnemySpec {
                name: "Pike's Bruiser".to_owned(),
                srd_statblock_id: "tough".to_owned(),
                count: 9,
                starting_zone: Some("not_a_real_zone".to_owned()),
            },
        ],
        allies: vec![EncounterAllySpec {
            name: "Nell Bracken".to_owned(),
            srd_statblock_id: "commoner".to_owned(),
            starting_zone: Some("backline".to_owned()),
        }],
    };
    let checked = validate_encounter_spec(valid, 3).expect("valid SRD 5.2.1 encounter");
    assert_eq!(checked.title, "Skirmish at the Lantern Inn");
    assert_eq!(checked.enemies[0].srd_statblock_id, "bandit_captain");
    assert_eq!(checked.enemies[1].count, MAXIMUM_ENEMY_GROUP_COUNT);
    assert_eq!(checked.enemies[1].starting_zone, None);
    assert_eq!(checked.allies.len(), 1);

    // Non-SRD / unknown statblock ids must be rejected outright.
    let unknown = EncounterSpec {
        title: "Bad".to_owned(),
        setting_archetype: SettingArchetype::CavernOrCrypt,
        lighting: EncounterLighting::Darkness,
        surprise: EncounterSurprise::None,
        enemies: vec![EncounterEnemySpec {
            name: "Eye Monster".to_owned(),
            srd_statblock_id: "unknown_monster_id".to_owned(),
            count: 1,
            starting_zone: None,
        }],
        allies: Vec::new(),
    };
    assert!(validate_encounter_spec(unknown, 5).is_err());

    // High-tier monsters (e.g. archmage) are disallowed for a level-1 party.
    let over_tier = EncounterSpec {
        title: "Too Strong".to_owned(),
        setting_archetype: SettingArchetype::CastleHall,
        lighting: EncounterLighting::Bright,
        surprise: EncounterSurprise::None,
        enemies: vec![EncounterEnemySpec {
            name: "Grand Magus".to_owned(),
            srd_statblock_id: "archmage".to_owned(),
            count: 1,
            starting_zone: None,
        }],
        allies: Vec::new(),
    };
    assert!(validate_encounter_spec(over_tier.clone(), 1).is_err());
    assert!(validate_encounter_spec(over_tier, 11).is_ok());
}

#[test]
fn place_kind_maps_deterministically_to_setting_archetype_and_level() {
    assert_eq!(
        SettingArchetype::from_place_kind(PlaceKind::Tavern),
        SettingArchetype::TavernInterior
    );
    assert_eq!(
        SettingArchetype::TavernInterior.preferred_level_id(),
        BARN_LEVEL_ID
    );
    assert_eq!(
        SettingArchetype::from_place_kind(PlaceKind::Street).preferred_level_id(),
        GHOST_TOWN_LEVEL_ID
    );
    assert_eq!(
        SettingArchetype::from_place_kind(PlaceKind::Dungeon).preferred_level_id(),
        CHURCH_LEVEL_ID
    );
}

#[test]
fn fallback_encounter_from_atlas_builds_scene_matched_roster_for_room_occupants() {
    let mut atlas = WorldAtlas::seed_free_roam();
    assert!(
        fallback_encounter_from_atlas(Some(&atlas)).is_none(),
        "empty room without occupants/NPCs returns None"
    );
    let node = atlas.current_node_mut().expect("current node");
    node.kind = PlaceKind::Tavern;
    node.room_state
        .as_mut()
        .expect("room state")
        .occupants
        .push(crate::world::atlas::RoomOccupant {
            name: "Orrin Pike".to_owned(),
            look: "weathered dock tough in a waxed coat".to_owned(),
            voice_gender: None,
            voice_age: None,
            portrait_media: Some("npc-portrait-orrin.png".to_owned()),
            zone_id: "center".to_owned(),
            activity: "blocking the tavern door".to_owned(),
        });
    node.npcs.push(crate::world::atlas::AtlasNpc {
        name: "Garrick Vane".to_owned(),
        look: "lean knife-fighter".to_owned(),
        voice_gender: None,
        voice_age: None,
        portrait_media: None,
        visual_condition: None,
    });

    let spec = fallback_encounter_from_atlas(Some(&atlas)).expect("fallback encounter");
    assert_eq!(spec.setting_archetype, SettingArchetype::TavernInterior);
    assert_eq!(spec.enemies.len(), 2);
    assert_eq!(spec.enemies[0].name, "Orrin Pike");
    assert_eq!(spec.enemies[0].srd_statblock_id, "tough");
    assert_eq!(spec.enemies[1].name, "Garrick Vane");
    assert_eq!(spec.enemies[1].srd_statblock_id, "bandit");
}

#[tokio::test]
async fn collect_hero_and_npc_visuals_signs_portraits_and_uploads_standees() {
    use axum::body::Bytes;
    use axum::extract::Path as UrlPath;
    use axum::routing::post;
    use tokio::net::TcpListener;

    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    let media_dir = assets.join("media");
    std::fs::create_dir_all(&media_dir).unwrap();
    // Minimal valid PNG header bytes for disk presence & standee upload test.
    let fake_png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 1, 2, 3];
    std::fs::write(media_dir.join("head-3.png"), &fake_png).unwrap();
    std::fs::write(media_dir.join("ref-3.png"), &fake_png).unwrap();
    std::fs::write(media_dir.join("npc-portrait-orrin.png"), &fake_png).unwrap();

    let files = crate::playground::PlaygroundFiles::new(assets, dir.path().join("pkg"));
    let log = Arc::new(crate::event_log::EventLog::default());
    let app = Arc::new(AppState::new(
        df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
            df_table::testkit::MARKER_KIND,
        ])),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));

    let mut atlas = WorldAtlas::seed_free_roam();
    atlas.set_npc_portrait("Orrin Pike", "npc-portrait-orrin.png".to_owned());

    let mut seated = BTreeMap::new();
    seated.insert(1, "hero-3".to_owned());
    let party_sheets = vec![serde_json::json!({
        "id": "hero-3",
        "class": "Fighter",
        "species": "Elf",
        "attacks": [{ "id": "rapier", "kind": "melee" }],
        "equipment": ["Leather Armor"]
    })];
    let npcs = vec![(
        "orrin_pike".to_owned(),
        "Orrin Pike".to_owned(),
        "tough".to_owned(),
    )];

    let (mut visuals, uploads, model_uploads) =
        collect_hero_and_npc_visuals(&app, &party_sheets, &seated, &npcs, Some(&atlas)).await;
    assert!(model_uploads.is_empty());
    assert_eq!(
        visuals.get("hero-3").and_then(|v| v.class_id.as_deref()),
        Some("fighter")
    );
    assert_eq!(
        visuals.get("hero-3").and_then(|v| v.species_id.as_deref()),
        Some("elf")
    );
    assert_eq!(
        visuals.get("hero-3").and_then(|v| v.anim_style.as_deref()),
        Some("duelist")
    );
    assert_eq!(
        visuals
            .get("orrin_pike")
            .and_then(|v| v.anim_style.as_deref()),
        Some("berserker")
    );
    assert!(
        visuals
            .get("hero-3")
            .and_then(|v| v.portrait_url.as_deref())
            .is_some_and(|u| u.starts_with("/playground/media/head-3.png")),
        "expected signed hero headshot URL, got {visuals:?}"
    );
    assert!(
        visuals
            .get("orrin_pike")
            .and_then(|v| v.portrait_url.as_deref())
            .is_some_and(|u| u.starts_with("/playground/media/npc-portrait-orrin.png")),
        "expected signed NPC portrait URL, got {visuals:?}"
    );
    assert_eq!(uploads.len(), 2);
    assert!(uploads.iter().any(|u| {
        u.combatant_id == "hero-3" && u.file_name == "ref-3.png" && u.mode == "turnaround_front"
    }));
    assert!(uploads.iter().any(|u| {
        u.combatant_id == "orrin_pike"
            && u.file_name == "npc-portrait-orrin.png"
            && u.mode == "portrait_bust"
    }));

    let uploaded_ids: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let uploaded_slot = Arc::clone(&uploaded_ids);
    let mock_router = axum::Router::new().route(
        "/battle/standee/{level}/{combatant}",
        post(
            move |UrlPath((level, combatant)): UrlPath<(String, String)>, body: Bytes| {
                let slot = Arc::clone(&uploaded_slot);
                async move {
                    assert!(!body.is_empty());
                    slot.lock().unwrap().push(combatant.clone());
                    Json(serde_json::json!({
                        "standee_url": format!("/battle/standee/{level}/{combatant}.png")
                    }))
                }
            },
        ),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });
    let base_url = format!("http://{addr}");

    upload_standees_to_battle_host(&app, &base_url, "34eb266d", &uploads, &mut visuals).await;
    assert_eq!(
        visuals.get("hero-3").and_then(|v| v.standee_url.as_deref()),
        Some("/battle/standee/34eb266d/hero-3.png")
    );
    assert_eq!(
        visuals
            .get("orrin_pike")
            .and_then(|v| v.standee_url.as_deref()),
        Some("/battle/standee/34eb266d/orrin_pike.png")
    );
    assert_eq!(uploaded_ids.lock().unwrap().len(), 2);
    server.abort();
}

#[tokio::test]
async fn collect_hero_and_npc_visuals_uploads_ready_hero_glb_and_falls_back_when_absent() {
    use axum::body::Bytes;
    use axum::extract::Path as UrlPath;
    use axum::http::HeaderMap;
    use axum::routing::post;
    use tokio::net::TcpListener;

    let dir = tempfile::tempdir().unwrap();
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
    let log = Arc::new(crate::event_log::EventLog::default());
    let app = Arc::new(AppState::new(
        df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
            df_table::testkit::MARKER_KIND,
        ])),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));

    // Write a rigged GLB for hero-1 only; hero-2 has none yet and must keep standee fallback.
    let hero_one_glb = crate::creation::model_3d::hero_glb_path(app.players_dir(), 1);
    std::fs::create_dir_all(hero_one_glb.parent().unwrap()).unwrap();
    let fake_glb = b"glTF\x02\x00\x00\x00\x14\x00\x00\x00fake-glb-payload".to_vec();
    std::fs::write(&hero_one_glb, &fake_glb).unwrap();

    let mut seated = BTreeMap::new();
    seated.insert(1_u64, "hero-1".to_owned());
    seated.insert(2_u64, "hero-2".to_owned());
    let party_sheets = vec![
        serde_json::json!({
            "id": "hero-1",
            "class": "Paladin",
            "species": "Dwarf",
            "attacks": [{ "id": "longsword", "kind": "melee" }],
            "equipment": ["Chain Mail", "Shield"]
        }),
        serde_json::json!({
            "id": "hero-2",
            "class": "Wizard",
            "species": "Gnome",
            "attacks": [{ "id": "fire_bolt", "kind": "ranged" }],
            "equipment": ["Quarterstaff"]
        }),
    ];

    let (mut visuals, _standees, model_uploads) =
        collect_hero_and_npc_visuals(&app, &party_sheets, &seated, &[], None).await;
    assert_eq!(model_uploads.len(), 1);
    assert_eq!(model_uploads[0].combatant_id, "hero-1");
    assert_eq!(
        visuals.get("hero-1").and_then(|v| v.anim_style.as_deref()),
        Some("heavy_knight")
    );
    assert_eq!(
        visuals.get("hero-2").and_then(|v| v.anim_style.as_deref()),
        Some("arcane_caster")
    );

    let received: Arc<Mutex<Vec<(String, String, usize)>>> = Arc::new(Mutex::new(Vec::new()));
    let received_slot = Arc::clone(&received);
    let mock_router = axum::Router::new().route(
        "/battle/model/{level}/{combatant}",
        post(
            move |UrlPath((level, combatant)): UrlPath<(String, String)>,
                  headers: HeaderMap,
                  body: Bytes| {
                let slot = Arc::clone(&received_slot);
                async move {
                    let ct = headers
                        .get(axum::http::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_owned();
                    slot.lock()
                        .unwrap()
                        .push((combatant.clone(), ct, body.len()));
                    Json(serde_json::json!({
                        "model_url": format!("/battle/model/{level}/{combatant}.glb")
                    }))
                }
            },
        ),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });
    let base_url = format!("http://{addr}");

    upload_models_to_battle_host(&app, &base_url, "34eb266d", &model_uploads, &mut visuals).await;

    assert_eq!(
        visuals.get("hero-1").and_then(|v| v.model_url.as_deref()),
        Some("/battle/model/34eb266d/hero-1.glb")
    );
    assert_eq!(
        visuals.get("hero-2").and_then(|v| v.model_url.as_deref()),
        None,
        "absent hero GLB leaves model_url None so standee fallback renders"
    );
    let uploaded = received.lock().unwrap();
    assert_eq!(uploaded.len(), 1);
    assert_eq!(uploaded[0].0, "hero-1");
    assert_eq!(uploaded[0].1, "model/gltf-binary");
    assert_eq!(uploaded[0].2, fake_glb.len());
    server.abort();
}

#[tokio::test]
async fn repeated_battles_and_restarts_bill_only_new_spend_records_with_after_id() {
    use axum::extract::Query;
    use axum::routing::{get, post};
    use tokio::net::TcpListener;

    #[derive(Deserialize)]
    struct SpendCursorQuery {
        #[serde(default)]
        after_id: Option<u64>,
    }

    let dir = tempfile::tempdir().unwrap();
    let make_app = || {
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let app = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
                df_table::testkit::MARKER_KIND,
            ])),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        app.spend().set_enforced(true);
        app.spend().set_account_balance("seat-1", 10_000_000);
        app.spend().contribute("seat-1", 500).unwrap();
        app
    };

    let spend_records: Arc<Mutex<Vec<serde_json::Value>>> =
        Arc::new(Mutex::new(vec![serde_json::json!({
            "id": 1,
            "kind": "music",
            "tier": "combat",
            "provider": "elevenlabs",
            "model": "music_v2",
            "supplier_micro_usd": 460_000
        })]));
    let seen_after_ids: Arc<Mutex<Vec<Option<u64>>>> = Arc::new(Mutex::new(Vec::new()));
    let records_for_route = Arc::clone(&spend_records);
    let queries_for_route = Arc::clone(&seen_after_ids);

    let mock_router = axum::Router::new()
        .route(
            "/battle/spend/church",
            get(move |Query(query): Query<SpendCursorQuery>| {
                let records_slot = Arc::clone(&records_for_route);
                let queries_slot = Arc::clone(&queries_for_route);
                async move {
                    queries_slot.lock().unwrap().push(query.after_id);
                    // Intentionally return full cumulative history even when after_id is
                    // passed to prove client-side high-water deduplication also prevents
                    // double-billing alongside the server filter.
                    let records = records_slot.lock().unwrap().clone();
                    Json(serde_json::json!({
                        "level": "church",
                        "pending_count": 0,
                        "records": records
                    }))
                }
            }),
        )
        .route(
            "/battle/pool/church",
            post(|| async { StatusCode::NO_CONTENT }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });
    let base_url = format!("http://{addr}");

    // Battle #1: bills record id=1 ($0.552 = 552_000 micro-USD at 20% margin).
    let app = make_app();
    app.battle_session()
        .set_test_active_level_url("church", base_url.clone(), BTreeMap::new());
    let _ = finish_battle(&app, None).await;
    assert_eq!(app.spend().snapshot().entries.len(), 1);
    assert_eq!(app.spend().snapshot().total_billed_micro_usd, 552_000);

    // Battle #2 adds record id=2 (cumulative history now has [1, 2]).
    // Must send ?after_id=1 and bill ONLY id=2 (never re-billing id=1!).
    spend_records.lock().unwrap().push(serde_json::json!({
        "id": 2,
        "kind": "music",
        "tier": "combat",
        "provider": "elevenlabs",
        "model": "music_v2",
        "supplier_micro_usd": 460_000
    }));
    app.battle_session()
        .set_test_active_level_url("church", base_url.clone(), BTreeMap::new());
    let _ = finish_battle(&app, None).await;
    assert_eq!(app.spend().snapshot().entries.len(), 2);
    assert_eq!(
        app.spend().snapshot().total_billed_micro_usd,
        1_104_000,
        "Battle #2 must bill ONLY id=2 ($0.552), never re-billing Battle #1's id=1"
    );
    assert_eq!(
        seen_after_ids.lock().unwrap().as_slice(),
        &[None, Some(1)],
        "Battle #2 must send ?after_id=1"
    );

    // Simulate a host restart: brand-new AppState reading the same players_dir must load
    // battle_spend_sync.json (watermark=2), send ?after_id=2, and bill ONLY id=3.
    spend_records.lock().unwrap().push(serde_json::json!({
        "id": 3,
        "kind": "music",
        "tier": "combat",
        "provider": "elevenlabs",
        "model": "music_v2",
        "supplier_micro_usd": 460_000
    }));
    let restarted_app = make_app();
    assert_eq!(
        restarted_app.spend().snapshot().entries.len(),
        2,
        "persisted session pool retains Battle #1 and #2 entries across restart"
    );
    restarted_app
        .battle_session()
        .set_test_active_level_url("church", base_url, BTreeMap::new());
    let _ = finish_battle(&restarted_app, None).await;
    assert_eq!(
        restarted_app.spend().snapshot().entries.len(),
        3,
        "restarted host bills only new record id=3, skipping persisted ids 1..=2"
    );
    assert_eq!(
        restarted_app.spend().snapshot().total_billed_micro_usd,
        1_656_000,
        "total across 3 battles + restart is exactly 3 * $0.552"
    );
    assert_eq!(seen_after_ids.lock().unwrap().last(), Some(&Some(2)));

    server.abort();
}

#[test]
fn derive_hero_weapon_loadout_maps_structured_attacks_equipment_and_class_fallbacks() {
    let fighter_sheet = serde_json::json!({
        "attacks": [{ "id": "longsword" }, { "id": "javelin" }],
        "equipment": ["Chain Mail", "Shield"]
    });
    let fighter =
        derive_hero_weapon_loadout(Some("fighter"), Some(&fighter_sheet)).expect("fighter");
    assert_eq!(fighter.main_hand.as_deref(), Some("longsword"));
    assert_eq!(fighter.off_hand.as_deref(), Some("shield"));
    assert_eq!(fighter.ranged.as_deref(), Some("javelin"));
    assert!(!fighter.versatile_two_handed);

    let ranger_sheet = serde_json::json!({
        "attacks": [{ "id": "scimitar" }, { "id": "shortsword" }, { "id": "longbow" }],
        "equipment": ["Studded Leather Armor"]
    });
    let ranger = derive_hero_weapon_loadout(Some("ranger"), Some(&ranger_sheet)).expect("ranger");
    assert_eq!(ranger.main_hand.as_deref(), Some("scimitar"));
    assert_eq!(ranger.off_hand.as_deref(), Some("shortsword"));
    assert_eq!(ranger.ranged.as_deref(), Some("longbow"));

    let wizard_sheet = serde_json::json!({
        "attacks": [{ "id": "quarterstaff" }],
        "equipment": ["Spellbook"]
    });
    let wizard = derive_hero_weapon_loadout(Some("wizard"), Some(&wizard_sheet)).expect("wizard");
    assert_eq!(wizard.main_hand.as_deref(), Some("quarterstaff"));
    assert_eq!(wizard.focus.as_deref(), Some("spellbook"));
    assert!(wizard.versatile_two_handed);

    let fallback = derive_hero_weapon_loadout(Some("barbarian"), None).expect("barbarian");
    assert_eq!(fallback.main_hand.as_deref(), Some("greataxe"));
    assert_eq!(fallback.ranged.as_deref(), Some("handaxe"));
}
