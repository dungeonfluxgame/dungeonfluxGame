//! Rate-limiting, custody, account-grant, battle, visual-mode, and host-control route tests.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{RATE_LIMIT_PRUNE_THRESHOLD, check_sliding_window};

#[test]
fn sliding_window_blocks_over_limit_and_prunes_expired_buckets() {
    let buckets: Mutex<HashMap<u64, VecDeque<Instant>>> = Mutex::new(HashMap::new());
    let window = Duration::from_secs(60);
    for _ in 0..3 {
        assert!(check_sliding_window(&buckets, 1, window, 3).is_ok());
    }
    let retry_after = check_sliding_window(&buckets, 1, window, 3).unwrap_err();
    assert!(retry_after >= 1);

    // Seed more than RATE_LIMIT_PRUNE_THRESHOLD expired buckets and confirm pruning runs.
    let expired = Instant::now() - Duration::from_secs(120);
    {
        let mut guard = buckets.lock().unwrap();
        for key in 100..(100 + RATE_LIMIT_PRUNE_THRESHOLD as u64 + 10) {
            guard.insert(key, VecDeque::from([expired]));
        }
    }
    assert!(check_sliding_window(&buckets, 2, window, 3).is_ok());
    let guard = buckets.lock().unwrap();
    assert_eq!(guard.len(), 2);
    assert!(guard.contains_key(&1));
    assert!(guard.contains_key(&2));
}

#[test]
fn host_grant_requires_matching_table_id_and_fails_closed() {
    use df_campaign::account_grant::AccountRole;

    use super::is_host_grant_authorized;

    assert!(is_host_grant_authorized(
        AccountRole::Host,
        Some("table-alpha"),
        Some("table-alpha")
    ));
    assert!(!is_host_grant_authorized(
        AccountRole::Host,
        None,
        Some("table-alpha")
    ));
    assert!(!is_host_grant_authorized(
        AccountRole::Host,
        Some("table-alpha"),
        None
    ));
    assert!(!is_host_grant_authorized(
        AccountRole::Host,
        Some("table-alpha"),
        Some("table-beta")
    ));
    assert!(!is_host_grant_authorized(
        AccountRole::Host,
        Some("   "),
        Some("   ")
    ));
    assert!(!is_host_grant_authorized(
        AccountRole::Player,
        Some("table-alpha"),
        Some("table-alpha")
    ));
}

#[test]
fn verified_account_id_rejects_raw_impersonation_and_accepts_signed_grant_or_own_seat() {
    use df_campaign::account_grant::{AccountGrantClaims, AccountRole, mint};

    use crate::seat::book::VerifiedAccountId;
    use crate::seat::request::SeatError;

    const SECRET: &[u8] = b"routes-test-account-secret-0123456789";

    // Unauthenticated seat cannot pass raw account_id or empty string.
    assert_eq!(
        VerifiedAccountId::resolve(None, "victim_acct", Some(SECRET), 5_000),
        Err(SeatError::NotApplied)
    );
    assert_eq!(
        VerifiedAccountId::resolve(None, "", Some(SECRET), 5_000),
        Err(SeatError::NotApplied)
    );

    // Authenticated seat can link with empty string or matching own account_id, never another.
    assert_eq!(
        VerifiedAccountId::resolve(Some("acct_alice"), "", Some(SECRET), 5_000)
            .unwrap()
            .as_str(),
        "acct_alice"
    );
    assert_eq!(
        VerifiedAccountId::resolve(Some("acct_alice"), "acct_alice", Some(SECRET), 5_000)
            .unwrap()
            .as_str(),
        "acct_alice"
    );
    assert_eq!(
        VerifiedAccountId::resolve(Some("acct_alice"), "acct_victim", Some(SECRET), 5_000),
        Err(SeatError::NotApplied)
    );

    // Signed DFACCT1 grant upgrades an unauthenticated seat, and rejects tampered/mismatched.
    let token = mint(
        SECRET,
        &AccountGrantClaims {
            account_id: "acct_alice".to_owned(),
            display_name: "Alice".to_owned(),
            role: AccountRole::Player,
            table_id: None,
            account_balance_micro_usd: None,
            issued_at_ms: 1_000,
            expires_at_ms: 10_000,
        },
    )
    .expect("mints token");
    assert_eq!(
        VerifiedAccountId::resolve(None, &token, Some(SECRET), 5_000)
            .unwrap()
            .as_str(),
        "acct_alice"
    );
    assert_eq!(
        VerifiedAccountId::resolve(None, &token, None, 5_000),
        Err(SeatError::AccountsNotAvailable)
    );
    assert_eq!(
        VerifiedAccountId::resolve(None, &format!("{token}0"), Some(SECRET), 5_000),
        Err(SeatError::NotApplied)
    );
    assert_eq!(
        VerifiedAccountId::resolve(Some("acct_bob"), &token, Some(SECRET), 5_000),
        Err(SeatError::NotApplied)
    );
}

#[tokio::test]
async fn guest_cannot_fabricate_pool_credits_when_enforced() {
    use std::sync::Arc;

    use axum::body::Bytes;
    use axum::extract::State;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};

    let dir = tempfile::tempdir().unwrap();
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
    let log = Arc::new(crate::event_log::EventLog::default());
    let state = Arc::new(crate::state::AppState::new(
        df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));
    state.spend().set_enforced(true);

    let raw_key = "1111111111111111111111111111111111111111111111111111111111111111";
    let mut headers = HeaderMap::new();
    headers.insert(
        df_playground::path::SEAT_KEY_HEADER,
        HeaderValue::from_static(raw_key),
    );
    let key_hash = crate::seat::key::KeyHash::from_headers(&headers).unwrap();
    {
        let mut open = state.seats().open().await.unwrap();
        open.books()
            .seat(&key_hash, 1, crate::seat::book::Holder::Guest, "Guest", 1);
        open.save(crate::seat::book::Book::Seats).await.unwrap();
    }

    let response = super::seat_pool_contribute(
        State(Arc::clone(&state)),
        headers,
        Ok(Bytes::from_static(br#"{"amount_cents":500}"#)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(state.spend().pool_balance_micro_usd(), 0);
}

#[tokio::test]
async fn seat_pool_contribute_honors_operation_id_idempotency() {
    use std::sync::Arc;

    use axum::body::Bytes;
    use axum::extract::State;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};

    let dir = tempfile::tempdir().unwrap();
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
    let log = Arc::new(crate::event_log::EventLog::default());
    let state = Arc::new(crate::state::AppState::new(
        df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));
    state.spend().set_enforced(true);
    state.spend().set_account_balance("seat-1", 10_000_000);

    let raw_key = "1111111111111111111111111111111111111111111111111111111111111111";
    let mut headers = HeaderMap::new();
    headers.insert(
        df_playground::path::SEAT_KEY_HEADER,
        HeaderValue::from_static(raw_key),
    );
    let key_hash = crate::seat::key::KeyHash::from_headers(&headers).unwrap();
    {
        let mut open = state.seats().open().await.unwrap();
        open.books()
            .seat(&key_hash, 1, crate::seat::book::Holder::Guest, "Guest", 1);
        open.save(crate::seat::book::Book::Seats).await.unwrap();
    }

    let payload = Bytes::from_static(br#"{"amount_cents":200,"operation_id":"op-1"}"#);
    let r1 = super::seat_pool_contribute(
        State(Arc::clone(&state)),
        headers.clone(),
        Ok(payload.clone()),
    )
    .await;
    assert_eq!(r1.status(), StatusCode::OK);
    let r2 = super::seat_pool_contribute(State(Arc::clone(&state)), headers, Ok(payload)).await;
    assert_eq!(r2.status(), StatusCode::OK);
    assert_eq!(state.spend().pool_balance_micro_usd(), 2_000_000);
    assert_eq!(state.spend().account_balance("seat-1"), Some(8_000_000));
}

#[tokio::test]
async fn hero_import_enforces_per_seat_rate_limit_and_per_owner_quota() {
    use std::sync::Arc;

    use axum::body::Bytes;
    use axum::extract::State;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};

    let dir = tempfile::tempdir().unwrap();
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
    let log = Arc::new(crate::event_log::EventLog::default());
    let state = Arc::new(crate::state::AppState::new(
        df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));

    let key1 = "1111111111111111111111111111111111111111111111111111111111111111";
    let key2 = "2222222222222222222222222222222222222222222222222222222222222222";
    let mut headers1 = HeaderMap::new();
    headers1.insert(
        df_playground::path::SEAT_KEY_HEADER,
        HeaderValue::from_static(key1),
    );
    let mut headers2 = HeaderMap::new();
    headers2.insert(
        df_playground::path::SEAT_KEY_HEADER,
        HeaderValue::from_static(key2),
    );
    let hash1 = crate::seat::key::KeyHash::of(key1);
    let hash2 = crate::seat::key::KeyHash::of(key2);
    let code = {
        let mut open = state.seats().open().await.unwrap();
        open.books()
            .seat(&hash1, 1, crate::seat::book::Holder::Guest, "Alice", 1);
        open.books()
            .seat(&hash2, 2, crate::seat::book::Holder::Guest, "Bob", 1);
        let card = open
            .books()
            .add_hero(1, "Aria", "Elf", "Ranger")
            .expect("seed hero");
        let code = open.books().export_hero(&hash1, card.id).expect("export");
        open.save(crate::seat::book::Book::Seats).await.unwrap();
        open.save(crate::seat::book::Book::Heroes).await.unwrap();
        code
    };

    // Route rate limit: 10 imports allowed per minute per seat, 11th returns 429.
    let body = Bytes::from(serde_json::to_vec(&serde_json::json!({ "code": code })).unwrap());
    for _ in 0..super::MAX_HERO_IMPORTS_PER_WINDOW {
        let resp = super::hero_import(
            State(Arc::clone(&state)),
            headers1.clone(),
            Ok(body.clone()),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
    }
    let limited = super::hero_import(
        State(Arc::clone(&state)),
        headers1.clone(),
        Ok(body.clone()),
    )
    .await;
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(
        limited
            .headers()
            .contains_key(axum::http::header::RETRY_AFTER)
    );

    // Seat 2 has its own independent rate-limit bucket.
    let seat2_resp = super::hero_import(State(Arc::clone(&state)), headers2, Ok(body)).await;
    assert_eq!(seat2_resp.status(), StatusCode::OK);

    // Per-owner hero quota: Books::add_hero and Books::import_hero cap at MAX_HEROES_PER_OWNER.
    let mut open = state.seats().open().await.unwrap();
    let existing = open.books().heroes_of(&hash1).unwrap().len();
    for idx in existing..crate::seat::book::MAX_HEROES_PER_OWNER {
        open.books()
            .add_hero(1, &format!("Hero {idx}"), "Human", "Fighter")
            .expect("under per-owner cap");
    }
    assert_eq!(
        open.books().add_hero(1, "Overflow", "Human", "Fighter"),
        Err(crate::seat::request::SeatError::HeroesFull)
    );
    assert_eq!(
        open.books().import_hero(&hash1, &code, 2),
        Err(crate::seat::request::SeatError::HeroesFull)
    );
    // Seat 2 is still well below its per-owner cap and can add heroes.
    assert!(
        open.books()
            .add_hero(2, "Bob Hero", "Dwarf", "Cleric")
            .is_ok()
    );
}

#[tokio::test]
async fn host_kick_in_play_revokes_key_blocks_rejoin_and_removes_battle_seat() {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use axum::http::{HeaderMap, HeaderValue};

    use crate::seat::key::{KeyHash, SeatCaller};
    use crate::seat::request::SeatError;

    let dir = tempfile::tempdir().unwrap();
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
    let log = Arc::new(crate::event_log::EventLog::default());
    let state = Arc::new(crate::state::AppState::new(
        df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));

    let host_key = "1111111111111111111111111111111111111111111111111111111111111111";
    let victim_key = "2222222222222222222222222222222222222222222222222222222222222222";
    let host_hash = KeyHash::of(host_key);
    let victim_hash = KeyHash::of(victim_key);
    {
        let mut open = state.seats().open().await.unwrap();
        open.books()
            .seat(&host_hash, 1, crate::seat::book::Holder::Guest, "Host", 1);
        open.books()
            .seat(&victim_hash, 2, crate::seat::book::Holder::Guest, "Bob", 2);
        let hero = open
            .books()
            .add_hero(2, "Bramble", "Halfling", "Rogue")
            .expect("hero");
        open.books()
            .choose_hero(&victim_hash, hero.id)
            .expect("choose hero");
        open.save(crate::seat::book::Book::Seats).await.unwrap();
        open.save(crate::seat::book::Book::Heroes).await.unwrap();
    }
    let mut mapping = BTreeMap::new();
    mapping.insert(1, "hero-1".to_owned());
    mapping.insert(2, "hero-2".to_owned());
    state.battle_session().set_test_active(mapping);

    let mut host_headers = HeaderMap::new();
    host_headers.insert(
        df_playground::path::SEAT_KEY_HEADER,
        HeaderValue::from_static(host_key),
    );
    let mut victim_headers = HeaderMap::new();
    victim_headers.insert(
        df_playground::path::SEAT_KEY_HEADER,
        HeaderValue::from_static(victim_key),
    );

    assert_eq!(
        SeatCaller::of(&state, &victim_headers)
            .await
            .unwrap()
            .seat(),
        2
    );
    assert_eq!(
        state
            .battle_session()
            .battle_for_seat(2)
            .unwrap()
            .actor_id
            .as_deref(),
        Some("hero-2")
    );
    let before_changes = state.change_count();

    super::revoke_kicked_seat_in_play(&state, 2)
        .await
        .expect("in-play kick revokes seat");

    // Slot and hero record remain in the story book, but the old key is rotated away.
    {
        let mut open = state.seats().open().await.unwrap();
        let slot = open.books().record_at(2).expect("slot preserved");
        assert_ne!(slot.key, victim_hash);
        assert!(slot.hero.is_some());
        assert!(open.books().seat_of(&victim_hash).is_none());
    }

    // Old key is immediately rejected by SeatCaller::of, JoinRequest::Returning, and headers.
    assert_eq!(
        SeatCaller::of(&state, &victim_headers).await.unwrap_err(),
        SeatError::UnknownKey
    );
    assert_eq!(
        super::rejoin(&state, &victim_hash).await.unwrap_err(),
        SeatError::UnknownKey
    );
    assert_eq!(state.seat_of_headers(&victim_headers).await, None);

    // Battle seat mapping was removed and change announcement fired to kill live streams.
    assert_eq!(
        state.battle_session().battle_for_seat(2).unwrap().actor_id,
        None
    );
    assert!(state.change_count() > before_changes);

    // Host seat and its battle actor remain unaffected.
    assert_eq!(
        SeatCaller::of(&state, &host_headers).await.unwrap().seat(),
        1
    );
    assert_eq!(
        state
            .battle_session()
            .battle_for_seat(1)
            .unwrap()
            .actor_id
            .as_deref(),
        Some("hero-1")
    );
}

#[test]
fn caller_address_ignores_forwarded_headers_when_peer_ip_absent() {
    use std::net::SocketAddr;

    use axum::Extension;
    use axum::extract::ConnectInfo;
    use axum::http::{HeaderMap, HeaderValue};

    use super::caller_address;

    let mut spoofed = HeaderMap::new();
    spoofed.insert(
        "x-forwarded-for",
        HeaderValue::from_static("10.0.0.1, 203.0.113.44"),
    );
    spoofed.insert("x-real-ip", HeaderValue::from_static("203.0.113.55"));

    // Absent ConnectInfo must NEVER trust X-Forwarded-For or X-Real-IP.
    assert_eq!(caller_address(None, &spoofed), "loopback");

    // Non-loopback peer ignores forwarded headers and uses the actual socket peer IP.
    let direct: SocketAddr = "198.51.100.9:51234".parse().unwrap();
    assert_eq!(
        caller_address(Some(Extension(ConnectInfo(direct))), &spoofed),
        "198.51.100.9"
    );

    // Loopback reverse proxy uses the rightmost valid X-Forwarded-For address.
    let proxy: SocketAddr = "127.0.0.1:51234".parse().unwrap();
    assert_eq!(
        caller_address(Some(Extension(ConnectInfo(proxy))), &spoofed),
        "203.0.113.44"
    );
}

#[cfg(feature = "dev-surfaces")]
#[tokio::test]
async fn withheld_seat_is_rejected_on_seat_transcribe() {
    use std::sync::Arc;

    use axum::body::Bytes;
    use axum::extract::State;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};
    use serde_json::Value;

    use df_playground::path::SEAT_KEY_HEADER;
    use df_playground::seat::wire::hex_digits;
    use df_table::identity::SeatId;

    use crate::engine::fence::{FenceUpdate, HoldKey};
    use crate::seat::book::{Book, Holder};
    use crate::seat::key::KeyHash;
    use crate::test_support::{STARTER_FILES, start};

    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let phone = hex_digits(&[43; 32]);
    let key_hash = KeyHash::of(&phone);
    {
        let mut open = state.seats().open().await.expect("opens books");
        open.books().seat(&key_hash, 1, Holder::Guest, "Cora", 1);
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

    let response = super::seat_transcribe(
        State(Arc::clone(state)),
        headers,
        Bytes::from_static(b"\0\0\0\0"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("reads body");
    let json: Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(json["error"]["cause"]["error"], "withheld", "{json}");
}

#[cfg(feature = "dev-surfaces")]
#[tokio::test]
async fn held_seat_is_blocked_before_host_choice_mutations_and_choose_hero() {
    use std::sync::Arc;

    use df_playground::seat::wire::{HostChoice, hex_digits};
    use df_table::identity::SeatId;

    use crate::engine::fence::{FenceUpdate, HoldKey};
    use crate::seat::book::{Book, Holder};
    use crate::seat::key::KeyHash;
    use crate::test_support::{STARTER_FILES, start};

    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let phone = hex_digits(&[44; 32]);
    let key_hash = KeyHash::of(&phone);
    let hero_id = {
        let mut open = state.seats().open().await.expect("opens books");
        open.books().seat(&key_hash, 1, Holder::Guest, "Host", 1);
        let hero = open
            .books()
            .add_hero(1, "Alden", "human", "fighter")
            .expect("adds hero")
            .id;
        open.save(Book::Seats).await.expect("saves seats");
        open.save(Book::Heroes).await.expect("saves heroes");
        hero
    };
    let _ = state.seats().take_host(1);

    // Place a sentinel save file to verify DeleteSave cannot delete it while seat 1 is held.
    let saves_dir = crate::seat::saves::saves_directory(state);
    std::fs::create_dir_all(&saves_dir).expect("creates saves dir");
    let sentinel = saves_dir.join("save-keep-me.json");
    std::fs::write(&sentinel, b"{}").expect("writes sentinel save");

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

    // HostChoice::DeleteSave and HostChoice::NewAdventure must fail BEFORE mutating state.
    let del_err = super::host_choice(
        state,
        1,
        HostChoice::DeleteSave,
        Some("save-keep-me".to_owned()),
    )
    .await
    .expect_err("held host cannot delete save");
    assert_eq!(del_err.key(), "engine");
    assert!(
        sentinel.exists(),
        "held HostChoice::DeleteSave must never delete save file on disk"
    );

    let new_adv_err = super::host_choice(state, 1, HostChoice::NewAdventure, None)
        .await
        .expect_err("held host cannot trigger NewAdventure");
    assert_eq!(new_adv_err.key(), "engine");

    // choose_hero must fail BEFORE changing the seat's hero or invoking look.make_pack.
    let hero_err = super::choose_hero(state, &key_hash, hero_id)
        .await
        .expect_err("held seat cannot choose hero");
    assert_eq!(hero_err.key(), "engine");
    let mut open = state.seats().open().await.expect("opens books");
    assert_eq!(
        open.books().seat_of(&key_hash).and_then(|r| r.hero),
        None,
        "held choose_hero must not mutate seat hero binding"
    );
    drop(open);

    // Route-level L-3 test: replaying seat_pool_contribute with mismatched amount returns 409.
    engine
        .fence(FenceUpdate::Clear { hold })
        .await
        .expect("clears hold");
    state.spend().set_account_balance("seat-1", 10_000_000);
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        df_playground::path::SEAT_KEY_HEADER,
        axum::http::HeaderValue::from_str(&phone).expect("header"),
    );
    let first = super::seat_pool_contribute(
        axum::extract::State(Arc::clone(state)),
        headers.clone(),
        Ok(axum::body::Bytes::from_static(
            br#"{"amount_cents":200,"operation_id":"op-route-1"}"#,
        )),
    )
    .await;
    assert_eq!(first.status(), axum::http::StatusCode::OK);
    let conflict = super::seat_pool_contribute(
        axum::extract::State(Arc::clone(state)),
        headers,
        Ok(axum::body::Bytes::from_static(
            br#"{"amount_cents":400,"operation_id":"op-route-1"}"#,
        )),
    )
    .await;
    assert_eq!(conflict.status(), axum::http::StatusCode::CONFLICT);
}

#[cfg(feature = "dev-surfaces")]
#[tokio::test]
async fn account_grant_seeds_balance_auto_funds_host_pool_and_respects_fincen_cap() {
    use std::sync::Arc;

    use axum::body::Bytes;
    use axum::extract::State;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};
    use df_campaign::account_grant::{AccountGrantClaims, AccountRole, mint};
    use df_playground::path::{LINK_HEADER, SEAT_KEY_HEADER};
    use df_playground::seat::wire::{JoinRequest, hex_digits};
    use df_table::ports::Clock as _;
    use serde_json::Value;

    use crate::observe::WallClock;
    use crate::test_support::{STARTER_FILES, start};

    const SECRET: &[u8] = b"alpha-008-pool-funding-test-secret-01234";

    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    state.set_account_secret(SECRET.to_vec());
    state.spend().set_enforced(true);

    let now = WallClock.now_ms();
    let host_grant = mint(
        SECRET,
        &AccountGrantClaims {
            account_id: "acct_alpha_host".to_owned(),
            display_name: "Alpha Dev".to_owned(),
            role: AccountRole::Host,
            table_id: None,
            account_balance_micro_usd: Some(10_000_000),
            issued_at_ms: now.saturating_sub(1_000),
            expires_at_ms: now + 60_000,
        },
    )
    .expect("mints host grant");

    let phone = hex_digits(&[0x55; 32]);
    let mut headers = HeaderMap::new();
    headers.insert(SEAT_KEY_HEADER, HeaderValue::from_str(&phone).unwrap());
    headers.insert(LINK_HEADER, HeaderValue::from_str(&host_grant).unwrap());

    let join_body = serde_json::to_vec(&JoinRequest::Account {
        code: state.seats().room_code(),
        token: Some(host_grant.clone()),
    })
    .unwrap();
    let join_resp = super::join(
        State(Arc::clone(state)),
        None,
        headers.clone(),
        Ok(Bytes::from(join_body.clone())),
    )
    .await;
    assert_eq!(join_resp.status(), StatusCode::OK);
    // Host auto-funds $2.00 (2_000_000 micro-USD) into pool, leaving $8.00 in account.
    assert_eq!(state.spend().pool_balance_micro_usd(), 2_000_000);
    assert_eq!(
        state.spend().account_balance("acct_alpha_host"),
        Some(8_000_000)
    );

    // Subsequent "Add $5 to session pool" (500 cents) -> 200 OK (pool $7.00, account $3.00).
    let add5 = super::seat_pool_contribute(
        State(Arc::clone(state)),
        headers.clone(),
        Ok(Bytes::from_static(br#"{"amount_cents":500}"#)),
    )
    .await;
    assert_eq!(add5.status(), StatusCode::OK);
    assert_eq!(state.spend().pool_balance_micro_usd(), 7_000_000);
    assert_eq!(
        state.spend().account_balance("acct_alpha_host"),
        Some(3_000_000)
    );

    // Trying to add another $5 with only $3.00 left returns 409 with a clear credit message.
    let over = super::seat_pool_contribute(
        State(Arc::clone(state)),
        headers.clone(),
        Ok(Bytes::from_static(br#"{"amount_cents":500}"#)),
    )
    .await;
    assert_eq!(over.status(), StatusCode::CONFLICT);
    let over_bytes = axum::body::to_bytes(over.into_body(), usize::MAX)
        .await
        .unwrap();
    let over_json: Value = serde_json::from_slice(&over_bytes).unwrap();
    assert_eq!(
        over_json["message"],
        "Insufficient account credit ($3.00 available) â€” add credit on your dashboard.",
        "{over_json}"
    );

    // Re-joining with the same grant preserves the debited $3.00 balance (no double-fund).
    let rejoin_resp = super::join(
        State(Arc::clone(state)),
        None,
        headers,
        Ok(Bytes::from(join_body)),
    )
    .await;
    assert_eq!(rejoin_resp.status(), StatusCode::OK);
    assert_eq!(state.spend().pool_balance_micro_usd(), 7_000_000);
    assert_eq!(
        state.spend().account_balance("acct_alpha_host"),
        Some(3_000_000)
    );

    // FinCEN closed-loop cap check: a grant claiming > $500 ($9,999) is strictly clamped to
    // MAX_SESSION_POOL_MICRO_USD ($500.00, strictly below $2,000 FinCEN ceiling).
    let cap_run = start(&STARTER_FILES).await;
    let cap_state = &cap_run.state;
    cap_state.set_account_secret(SECRET.to_vec());
    cap_state.spend().set_enforced(true);
    let whale_grant = mint(
        SECRET,
        &AccountGrantClaims {
            account_id: "acct_whale".to_owned(),
            display_name: "Whale".to_owned(),
            role: AccountRole::Host,
            table_id: None,
            account_balance_micro_usd: Some(9_999_000_000),
            issued_at_ms: now.saturating_sub(1_000),
            expires_at_ms: now + 60_000,
        },
    )
    .expect("mints whale grant");
    let whale_phone = hex_digits(&[0x66; 32]);
    let mut whale_headers = HeaderMap::new();
    whale_headers.insert(
        SEAT_KEY_HEADER,
        HeaderValue::from_str(&whale_phone).unwrap(),
    );
    whale_headers.insert(LINK_HEADER, HeaderValue::from_str(&whale_grant).unwrap());
    let whale_body = serde_json::to_vec(&JoinRequest::Account {
        code: cap_state.seats().room_code(),
        token: Some(whale_grant),
    })
    .unwrap();
    let whale_resp = super::join(
        State(Arc::clone(cap_state)),
        None,
        whale_headers,
        Ok(Bytes::from(whale_body)),
    )
    .await;
    assert_eq!(whale_resp.status(), StatusCode::OK);
    assert_eq!(cap_state.spend().pool_balance_micro_usd(), 2_000_000);
    assert_eq!(
        cap_state.spend().account_balance("acct_whale"),
        Some(crate::spend::MAX_SESSION_POOL_MICRO_USD - 2_000_000)
    );
}

#[cfg(feature = "dev-surfaces")]
#[tokio::test]
async fn lobby_start_is_declined_fail_closed_when_imagegen_is_required_and_off() {
    use df_playground::seat::wire::{LobbyStep, SeatIntentReply, hex_digits};

    use crate::seat::book::{Book, Holder};
    use crate::seat::key::KeyHash;
    use crate::test_support::{STARTER_FILES, start};

    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    state.set_require_imagegen(true);
    let phone = hex_digits(&[0x77; 32]);
    let key_hash = KeyHash::of(&phone);
    {
        let mut open = state.seats().open().await.expect("opens books");
        open.books().seat(&key_hash, 1, Holder::Guest, "Host", 1);
        open.save(Book::Seats).await.expect("saves seats");
    }
    let _ = state.seats().take_host(1);

    let reply = super::lobby_step(state, &key_hash, 1, 1, LobbyStep::Start)
        .await
        .expect("declined reply, not server error");
    assert_eq!(
        reply,
        SeatIntentReply::Declined {
            reason: crate::imagegen::IMAGEGEN_UNAVAILABLE_MESSAGE.to_owned(),
        }
    );
}

#[tokio::test]
async fn standalone_host_pause_save_succeeds_without_scenario_in_lobby_and_in_play() {
    use std::sync::Arc;

    use df_playground::seat::wire::{HostChoice, hex_digits};

    use crate::seat::book::{Book, Holder};
    use crate::seat::key::KeyHash;

    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::create_dir_all(&pkg).unwrap();
    let files = crate::playground::PlaygroundFiles::new(assets, pkg);
    let log = Arc::new(crate::event_log::EventLog::default());
    let state = Arc::new(crate::state::AppState::new(
        df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));
    crate::engine::routes::start_standalone_engine(&state).expect("starts standalone engine");

    let phone = hex_digits(&[0x88; 32]);
    let key_hash = KeyHash::of(&phone);
    {
        let mut open = state.seats().open().await.expect("opens books");
        open.books().seat(&key_hash, 1, Holder::Guest, "Host", 1);
        let hero = open
            .books()
            .add_hero(1, "Bram", "Human", "Fighter")
            .expect("adds hero");
        open.books()
            .choose_hero(&key_hash, hero.id)
            .expect("chooses hero");
        open.save(Book::Seats).await.expect("saves seats");
        open.save(Book::Heroes).await.expect("saves heroes");
    }
    let _ = state.seats().take_host(1);
    assert!(state.seats().scenario().is_none());

    // 1. Lobby pause & save succeeds (200 OK) with a clear table notice instead of 409.
    let lobby_choice = super::host_choice(&state, 1, HostChoice::PauseSave, None)
        .await
        .expect("standalone lobby PauseSave succeeds");
    assert_eq!(lobby_choice, HostChoice::PauseSave);
    assert!(
        state
            .seats()
            .talk()
            .notice_of(1)
            .is_some_and(|n| n.contains("saved")),
        "expected saved notice"
    );

    // 2. Move into active play (simulating standalone Start without a bash Scenario).
    let engine = state.engine().expect("engine runs");
    crate::seat::table::sit_down(engine, 1)
        .await
        .expect("seat 1 joins lobby");
    let _ = crate::seat::table::act(engine, 1, df_table::lobby::LobbyAction::Ready)
        .await
        .expect("seat 1 readies");
    let _ = crate::seat::table::act(engine, 1, df_table::lobby::LobbyAction::Start)
        .await
        .expect("seat 1 starts");
    {
        let mut open = state.seats().open().await.expect("opens books");
        open.books()
            .bind_persona(1, Some("hero-1"))
            .expect("binds persona");
        open.save(Book::Seats).await.expect("saves seats");
    }
    assert!(!crate::seat::lobby::gathering(&state).await);

    // In-play PauseSave stops the session, unbinds persona, posts notice, and returns to lobby.
    let play_choice = super::host_choice(&state, 1, HostChoice::PauseSave, None)
        .await
        .expect("standalone in-play PauseSave succeeds");
    assert_eq!(play_choice, HostChoice::PauseSave);
    assert!(
        crate::seat::lobby::gathering(&state).await,
        "in-play PauseSave must return standalone table to lobby"
    );
    assert_eq!(
        state
            .seats()
            .open()
            .await
            .unwrap()
            .books()
            .record_at(1)
            .and_then(|r| r.persona.clone()),
        None,
        "persona binding cleared on pause"
    );
    assert!(
        state
            .seats()
            .talk()
            .notice_of(1)
            .is_some_and(|n| n.contains("paused and saved")),
        "expected paused and saved notice"
    );
}

#[tokio::test]
async fn host_battle_routes_enforce_host_seat_and_finish_active_battle() {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    use crate::seat::book::Book;
    use crate::seat::key::KeyHash;
    use crate::state::AppState;

    async fn post_route(addr: std::net::SocketAddr, uri: &str, seat_key: &str) -> u16 {
        let mut stream = TcpStream::connect(addr).await.expect("connect");
        let req = format!(
            "POST {uri} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
             {}: {seat_key}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}",
            df_playground::path::SEAT_KEY_HEADER
        );
        stream.write_all(req.as_bytes()).await.expect("write");
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.expect("read");
        let text = String::from_utf8_lossy(&raw);
        text.lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .expect("status code")
    }

    let dir = tempfile::tempdir().expect("tempdir");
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
    let host_key = "1111111111111111111111111111111111111111111111111111111111111111";
    let guest_key = "2222222222222222222222222222222222222222222222222222222222222222";
    {
        let mut open = state.seats().open().await.expect("opens books");
        open.books().seat(
            &KeyHash::of(host_key),
            1,
            crate::seat::book::Holder::Guest,
            "Host",
            1,
        );
        open.books().seat(
            &KeyHash::of(guest_key),
            2,
            crate::seat::book::Holder::Guest,
            "Guest",
            2,
        );
        open.save(Book::Seats).await.expect("saves seats");
    }
    let _ = state.seats().take_host(1);

    let router = super::player_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    // Non-host seat is refused on both launch and finish routes.
    for uri in [
        df_playground::path::PLAY_SEAT_HOST_BATTLE,
        df_playground::path::PLAY_SEAT_HOST_BATTLE_FINISH,
    ] {
        let status = post_route(addr, uri, guest_key).await;
        assert_eq!(status, 403, "non-host must be forbidden on {uri}");
    }

    // Host seat can cleanly finish an active battle via POST /play/seat/host/battle/finish.
    state.battle_session().set_test_active_level_url(
        "34eb266d",
        crate::battle_session::DEFAULT_BATTLE_URL.to_owned(),
        BTreeMap::from([(1, "hero-1".to_owned())]),
    );
    assert!(state.battle_session().status().active);
    let status = post_route(
        addr,
        df_playground::path::PLAY_SEAT_HOST_BATTLE_FINISH,
        host_key,
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        !state.battle_session().status().active,
        "host finish route must clear active battle"
    );

    server.abort();
}

#[tokio::test]
async fn seat_roll_initiative_authenticates_non_host_launches_battle_and_guards_duplicates() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::Json;
    use axum::routing::{get, post};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    use crate::seat::book::Book;
    use crate::seat::key::KeyHash;
    use crate::seat::table;
    use crate::state::AppState;
    use df_table::lobby::LobbyAction;

    async fn send_post(addr: std::net::SocketAddr, header_line: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(addr).await.expect("connect");
        let uri = super::path::PLAY_SEAT_BATTLE_INITIATIVE;
        let req = format!(
            "POST {uri} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
             {header_line}Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"
        );
        stream.write_all(req.as_bytes()).await.expect("write");
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.expect("read");
        let text = String::from_utf8_lossy(&raw).into_owned();
        let status = text
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .expect("status code");
        let body = text
            .split_once("\r\n\r\n")
            .map(|(_, b)| b.to_owned())
            .unwrap_or_default();
        (status, body)
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let assets = dir.path().join("assets");
    let fixtures = assets.join("fixtures");
    std::fs::create_dir_all(&fixtures).expect("fixtures dir");
    std::fs::write(
        fixtures.join("table.json"),
        concat!(
            r#"{"name":"T","tv":{"place":"P","status":{"kind":"ok"},"elements":[]},"#,
            r#""phone":{"hero":"H","status":{"kind":"ok"}}}"#,
        ),
    )
    .expect("write fixture");
    let files = crate::playground::PlaygroundFiles::new(assets, dir.path().join("pkg"));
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
    crate::playground::reconcile_fixtures(&state).expect("reconcile fixtures");
    crate::engine::routes::start_standalone_engine(&state).expect("start standalone engine");

    let host_key = "1111111111111111111111111111111111111111111111111111111111111111";
    let guest_key = "2222222222222222222222222222222222222222222222222222222222222222";
    let unknown_key = "9999999999999999999999999999999999999999999999999999999999999999";
    let now = super::now_ms();
    {
        let mut open = state.seats().open().await.expect("opens books");
        open.books().seat(
            &KeyHash::of(host_key),
            1,
            crate::seat::book::Holder::Guest,
            "Aldric",
            now,
        );
        open.books().seat(
            &KeyHash::of(guest_key),
            2,
            crate::seat::book::Holder::Guest,
            "Lyra",
            now,
        );
        open.save(Book::Seats).await.expect("saves seats");
    }
    let _ = state.seats().take_host(1);
    let engine = state.engine().expect("engine");
    table::sit_down(engine, 1).await.expect("seat 1 joins");
    table::sit_down(engine, 2).await.expect("seat 2 joins");

    // Mock df-battle server counting launches.
    let launch_count = Arc::new(AtomicUsize::new(0));
    let counter_for_route = Arc::clone(&launch_count);
    let mock_battle = axum::Router::new()
        .route(
            "/battle/levels.json",
            get(|| async { Json(serde_json::json!({ "levels": [{ "id": "34eb266d" }] })) }),
        )
        .route(
            "/battle/launch/34eb266d",
            post(move || {
                let count = Arc::clone(&counter_for_route);
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    Json(serde_json::json!({ "ok": true }))
                }
            }),
        )
        .route(
            "/battle/state/34eb266d",
            get(|| async {
                Json(serde_json::json!({
                    "round": 1,
                    "phase": "active",
                    "winner": null,
                    "combatants": [{
                        "id": "hero-2",
                        "name": "Lyra",
                        "side": "heroes",
                        "hit_points": 20,
                        "maximum": 20
                    }]
                }))
            }),
        );
    let battle_listener = TcpListener::bind("127.0.0.1:0").await.expect("battle bind");
    let battle_addr = battle_listener.local_addr().expect("battle addr");
    let battle_server = tokio::spawn(async move {
        let _ = axum::serve(battle_listener, mock_battle).await;
    });
    state
        .battle_session()
        .set_test_upstream_url(format!("http://{battle_addr}"));

    let router = super::player_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    // 1. Missing or unknown seat key is refused with 401 Unauthorized.
    let (status, _) = send_post(addr, "").await;
    assert_eq!(status, 401, "missing seat key must be 401");
    let unknown_hdr = format!(
        "{}: {unknown_key}\r\n",
        df_playground::path::SEAT_KEY_HEADER
    );
    let (status, _) = send_post(addr, &unknown_hdr).await;
    assert_eq!(status, 401, "unseated caller must be 401");

    // 2. While still gathering in the lobby, rolling initiative is refused with 409 Conflict.
    let guest_hdr = format!("{}: {guest_key}\r\n", df_playground::path::SEAT_KEY_HEADER);
    let (status, _) = send_post(addr, &guest_hdr).await;
    assert_eq!(status, 409, "lobby gathering must return 409");
    assert_eq!(launch_count.load(Ordering::SeqCst), 0);

    // 3. Transition the table into live play; non-host Seat 2 launches battle cleanly.
    assert_eq!(
        table::act(engine, 1, LobbyAction::Ready)
            .await
            .expect("seat 1 ready"),
        table::ActionResult::Applied
    );
    assert_eq!(
        table::act(engine, 2, LobbyAction::Ready)
            .await
            .expect("seat 2 ready"),
        table::ActionResult::Applied
    );
    let start_outcome = match table::act(engine, 1, LobbyAction::Start).await {
        Err(crate::seat::request::SeatError::Engine {
            cause: crate::engine::report::EngineError::TooFast { retry_after_ms },
        }) => {
            tokio::time::sleep(std::time::Duration::from_millis(
                retry_after_ms.unwrap_or(1_000).saturating_add(50),
            ))
            .await;
            table::act(engine, 1, LobbyAction::Start)
                .await
                .expect("start game after pace window")
        }
        other => other.expect("start game"),
    };
    assert_eq!(start_outcome, table::ActionResult::Applied);
    assert!(
        !crate::seat::lobby::gathering(&state).await,
        "table must be in live play after LobbyAction::Start"
    );

    let (status, body) = send_post(addr, &guest_hdr).await;
    assert_eq!(
        status, 200,
        "non-host live play must launch 3D battle: {body}"
    );
    assert_eq!(launch_count.load(Ordering::SeqCst), 1);
    assert!(state.battle_session().status().active);
    let heard = state.seats().talk().snapshot_heard();
    assert!(
        heard.iter().any(|line| {
            line.text.contains("Lyra rolls Initiative") && line.text.contains("combat erupts")
        }),
        "expected initiative transcript beat, got: {heard:?}"
    );

    // 4. Duplicate launch while battle is active returns 409 Conflict without relaunching.
    let (dup_status, _) = send_post(addr, &guest_hdr).await;
    assert_eq!(dup_status, 409, "duplicate launch must return 409 Conflict");
    assert_eq!(
        launch_count.load(Ordering::SeqCst),
        1,
        "duplicate launch must not invoke df-battle a second time"
    );

    // 5. After finishing, cookie-based authentication (`df_seat_key`) also works cleanly.
    let _ = crate::battle_session::finish_battle(&state, None).await;
    let cookie_hdr = format!("Cookie: {}={guest_key}\r\n", crate::state::SEAT_KEY_COOKIE);
    let (cookie_status, cookie_body) = send_post(addr, &cookie_hdr).await;
    assert_eq!(
        cookie_status, 200,
        "cookie-authenticated non-host must launch battle: {cookie_body}"
    );
    assert_eq!(launch_count.load(Ordering::SeqCst), 2);

    let _ = crate::battle_session::finish_battle(&state, None).await;
    server.abort();
    battle_server.abort();
}

#[tokio::test]
async fn visual_mode_route_enforces_host_seat_and_syncs_tv_storyboard_live() {
    use std::sync::Arc;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    use crate::seat::book::Book;
    use crate::seat::key::KeyHash;
    use crate::state::AppState;
    use df_playground::overlay::Edit;
    use df_playground::scene::{StoryboardInset, VisualDisplayMode};
    use df_playground::seat::wire::PLAY_SEAT_VISUAL_MODE;

    async fn post_json(
        addr: std::net::SocketAddr,
        uri: &str,
        seat_key: &str,
        body: &str,
    ) -> (u16, String) {
        let mut stream = TcpStream::connect(addr).await.expect("connect");
        let req = format!(
            "POST {uri} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
             {}: {seat_key}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{body}",
            df_playground::path::SEAT_KEY_HEADER,
            body.len()
        );
        stream.write_all(req.as_bytes()).await.expect("write");
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.expect("read");
        let text = String::from_utf8_lossy(&raw).into_owned();
        let status = text
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .expect("status code");
        (status, text)
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let assets = dir.path().join("assets");
    std::fs::create_dir_all(assets.join("fixtures")).expect("fixtures dir");
    std::fs::write(
        assets.join("fixtures").join("painters_day.json"),
        r#"{
            "name": "Lobby",
            "description": "Test fixture",
            "tv": {
                "place": "",
                "status": {"kind": "ok"},
                "caption": null,
                "backdrop": null,
                "card": null,
                "pills": {"logo": "inline"},
                "party": [],
                "seats": null,
                "roleplay": {"title": null, "bubbles": [], "caption": null},
                "elements": []
            },
            "phone": {
                "hero": "The painter",
                "goal": null,
                "status": {"kind": "ok"},
                "narration": [],
                "suggested": [],
                "groups": [],
                "unavailable": [],
                "note": null,
                "image": null
            }
        }"#,
    )
    .expect("writes fixture");
    std::fs::create_dir_all(assets.join("media")).expect("media dir");
    std::fs::write(
        assets.join("media").join("inset-demo.png"),
        b"\x89PNG\r\n\x1a\ndemo",
    )
    .expect("writes inset media");
    std::fs::create_dir_all(dir.path().join("pkg")).expect("pkg dir");
    let files = crate::playground::PlaygroundFiles::new(assets, dir.path().join("pkg"));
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
    let host_key = "3333333333333333333333333333333333333333333333333333333333333333";
    let guest_key = "4444444444444444444444444444444444444444444444444444444444444444";
    {
        let mut open = state.seats().open().await.expect("opens books");
        open.books().seat(
            &KeyHash::of(host_key),
            1,
            crate::seat::book::Holder::Guest,
            "Host",
            10,
        );
        open.books().seat(
            &KeyHash::of(guest_key),
            2,
            crate::seat::book::Holder::Guest,
            "Guest",
            11,
        );
        open.books().set_host_seat(Some(1));
        open.save(Book::Seats).await.expect("saves seats");
    }
    let _ = state.seats().take_host(1);
    crate::playground::go_fixture(&state, "painters_day")
        .await
        .expect("shows fixture");
    state.narrative().push_storyboard_inset(StoryboardInset {
        id: 1,
        media: "inset-demo.png".to_owned(),
        caption: Some("Lantern flare".to_owned()),
        speaker: Some("Bram".to_owned()),
        shot: Some("tight_dramatic".to_owned()),
    });

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let app = super::player_router(Arc::clone(&state));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Default is FullFrame.
    assert_eq!(
        state.narrative().visual_mode(),
        VisualDisplayMode::FullFrame
    );

    // Non-host seat is refused with 403 not_host.
    let (guest_status, guest_raw) = post_json(
        addr,
        PLAY_SEAT_VISUAL_MODE,
        guest_key,
        r#"{"mode":"collage_pip"}"#,
    )
    .await;
    assert_eq!(guest_status, 403, "guest must be refused: {guest_raw}");
    assert_eq!(
        state.narrative().visual_mode(),
        VisualDisplayMode::FullFrame
    );

    // Host switches to CollagePip -> TV immediately receives Storyboard with kept inset.
    let (pip_status, pip_raw) = post_json(
        addr,
        PLAY_SEAT_VISUAL_MODE,
        host_key,
        r#"{"mode":"collage_pip"}"#,
    )
    .await;
    assert_eq!(pip_status, 200, "host switch to collage_pip: {pip_raw}");
    assert_eq!(
        state.narrative().visual_mode(),
        VisualDisplayMode::CollagePip
    );
    let Edit::Set(board) = state.playground().snapshot().scene.storyboard else {
        panic!("switching to collage_pip must push SceneChange::Storyboard");
    };
    assert_eq!(board.mode, VisualDisplayMode::CollagePip);
    assert_eq!(board.insets.len(), 1);
    assert_eq!(board.insets[0].media, "inset-demo.png");

    // Host switches to CollageStrip -> TV immediately receives CollageStrip.
    let (strip_status, strip_raw) = post_json(
        addr,
        PLAY_SEAT_VISUAL_MODE,
        host_key,
        r#"{"mode":"collage_strip"}"#,
    )
    .await;
    assert_eq!(
        strip_status, 200,
        "host switch to collage_strip: {strip_raw}"
    );
    let Edit::Set(strip_board) = state.playground().snapshot().scene.storyboard else {
        panic!("switching to collage_strip must push SceneChange::Storyboard");
    };
    assert_eq!(strip_board.mode, VisualDisplayMode::CollageStrip);
    assert_eq!(strip_board.insets.len(), 1);

    // Host switches back to FullFrame -> TV immediately hides active beat insets.
    let (full_status, full_raw) = post_json(
        addr,
        PLAY_SEAT_VISUAL_MODE,
        host_key,
        r#"{"mode":"full_frame"}"#,
    )
    .await;
    assert_eq!(full_status, 200, "host switch to full_frame: {full_raw}");
    let Edit::Set(full_board) = state.playground().snapshot().scene.storyboard else {
        panic!("switching back to full_frame must push SceneChange::Storyboard");
    };
    assert_eq!(full_board.mode, VisualDisplayMode::FullFrame);
    assert!(
        full_board.insets.is_empty(),
        "FullFrame mode must hide active beat insets cleanly"
    );

    server.abort();
}

#[cfg(feature = "dev-surfaces")]
#[tokio::test]
async fn dev_host_promote_claims_unhosted_and_force_transfers_host() {
    use std::sync::Arc;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    use crate::seat::book::Book;
    use crate::seat::key::KeyHash;
    use crate::seat::request::{HostPromoted, SeatReply};
    use crate::state::AppState;

    async fn post_dev_json(addr: std::net::SocketAddr, uri: &str, body: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(addr).await.expect("connect");
        let req = format!(
            "POST {uri} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.expect("write");
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.expect("read");
        let text = String::from_utf8_lossy(&raw).into_owned();
        let status = text
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .expect("status code");
        let body = text
            .split_once("\r\n\r\n")
            .map_or_else(String::new, |(_, b)| b.to_owned());
        (status, body)
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let assets = dir.path().join("assets");
    std::fs::create_dir_all(&assets).expect("assets dir");
    std::fs::create_dir_all(dir.path().join("pkg")).expect("pkg dir");
    let files = crate::playground::PlaygroundFiles::new(assets, dir.path().join("pkg"));
    let log = Arc::new(crate::event_log::EventLog::default());
    let state = Arc::new(AppState::new(
        df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
            df_table::testkit::MARKER_KIND,
        ])),
        crate::observe::HostEventSink::new(Arc::clone(&log), Arc::new(crate::observe::WallClock)),
        None,
        dir.path().to_path_buf(),
        files,
    ));
    let key1 = "1111111111111111111111111111111111111111111111111111111111111111";
    let key2 = "2222222222222222222222222222222222222222222222222222222222222222";
    {
        let mut open = state.seats().open().await.expect("opens books");
        open.books().seat(
            &KeyHash::of(key1),
            1,
            crate::seat::book::Holder::Guest,
            "Alice",
            10,
        );
        open.books().seat(
            &KeyHash::of(key2),
            2,
            crate::seat::book::Holder::Guest,
            "Bob",
            11,
        );
        open.save(Book::Seats).await.expect("saves seats");
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let app = super::dev_router(Arc::clone(&state));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Unknown seat is rejected with 404.
    let (unknown_status, unknown_body) =
        post_dev_json(addr, super::path::HOST, r#"{"seat":9}"#).await;
    assert_eq!(unknown_status, 404, "unknown seat: {unknown_body}");
    assert_eq!(state.seats().host_seat(), None);

    // Promote unhosted seat 1.
    let (status1, body1) = post_dev_json(addr, super::path::HOST, r#"{"seat":1}"#).await;
    assert_eq!(status1, 200, "promote seat 1: {body1}");
    let reply1: SeatReply<HostPromoted> =
        serde_json::from_str(&body1).expect("parses HostPromoted reply");
    let promoted1 = match reply1 {
        SeatReply::Done { value } => value,
        SeatReply::Rejected { error, .. } => panic!("unexpected error: {error}"),
    };
    assert_eq!(
        promoted1,
        HostPromoted {
            seat: 1,
            previous_host: None,
        }
    );
    assert_eq!(state.seats().host_seat(), Some(1));
    assert_eq!(
        state
            .seats()
            .open()
            .await
            .expect("open")
            .books()
            .host_seat(),
        Some(1)
    );

    // force=false refuses to steal host from seat 1.
    let (refused_status, refused_body) =
        post_dev_json(addr, super::path::HOST, r#"{"seat":2,"force":false}"#).await;
    assert_eq!(
        refused_status, 409,
        "force=false must refuse: {refused_body}"
    );
    assert_eq!(state.seats().host_seat(), Some(1));

    // Default force=true force-transfers host from seat 1 to seat 2.
    let (status2, body2) = post_dev_json(addr, super::path::HOST, r#"{"seat":2}"#).await;
    assert_eq!(status2, 200, "force-transfer to seat 2: {body2}");
    let reply2: SeatReply<HostPromoted> =
        serde_json::from_str(&body2).expect("parses HostPromoted reply");
    let promoted2 = match reply2 {
        SeatReply::Done { value } => value,
        SeatReply::Rejected { error, .. } => panic!("unexpected error: {error}"),
    };
    assert_eq!(
        promoted2,
        HostPromoted {
            seat: 2,
            previous_host: Some(1),
        }
    );
    assert_eq!(state.seats().host_seat(), Some(2));
    assert_eq!(
        state
            .seats()
            .open()
            .await
            .expect("open")
            .books()
            .host_seat(),
        Some(2)
    );

    let lines = log.newest(64);
    assert!(
        lines
            .iter()
            .any(|line| line.text.contains("SEAT host promoted seat=1 source=dev")),
        "expected seat=1 promotion log in {lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.text.contains("SEAT host promoted seat=2 source=dev")),
        "expected seat=2 promotion log in {lines:?}"
    );

    server.abort();
}

#[tokio::test]
async fn fifo_host_auto_promotion_picks_earliest_joined_remaining_seat() {
    use crate::seat::HostTake;
    use crate::seat::book::Book;
    use crate::seat::key::KeyHash;

    let dir = tempfile::tempdir().expect("tempdir");
    let desk = crate::seat::SeatDesk::new(dir.path().to_path_buf());
    let key1 = KeyHash::of("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    let key2 = KeyHash::of("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
    let key3 = KeyHash::of("cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc");
    {
        let mut open = desk.open().await.expect("open");
        open.books()
            .seat(&key1, 1, crate::seat::book::Holder::Guest, "Alice", 100);
        open.books()
            .seat(&key3, 3, crate::seat::book::Holder::Guest, "Cara", 150);
        open.books()
            .seat(&key2, 2, crate::seat::book::Holder::Guest, "Bob", 200);
        open.save(Book::Seats).await.expect("save");
    }
    assert_eq!(
        desk.claim_host(1).await.expect("claim 1"),
        HostTake::Claimed
    );

    // Removing host seat 1 promotes seat 3 (joined_ms=150) over seat 2 (joined_ms=200).
    {
        let mut open = desk.open().await.expect("open");
        open.books().free(1);
        desk.release_host(1);
        assert_eq!(desk.promote_fifo_host(open.books()), Some(3));
        assert_eq!(desk.host_seat(), Some(3));
        assert_eq!(open.books().host_seat(), Some(3));
        // Calling again while valid host 3 exists is a no-op.
        assert_eq!(desk.promote_fifo_host(open.books()), None);
        open.save(Book::Seats).await.expect("save");
    }

    // Removing host seat 3 promotes remaining solo seat 2.
    {
        let mut open = desk.open().await.expect("open");
        open.books().free(3);
        desk.release_host(3);
        assert_eq!(desk.promote_fifo_host(open.books()), Some(2));
        assert_eq!(desk.host_seat(), Some(2));
        assert_eq!(open.books().host_seat(), Some(2));
        open.save(Book::Seats).await.expect("save");
    }

    // Removing last seat clears host to None.
    {
        let mut open = desk.open().await.expect("open");
        open.books().free(2);
        desk.release_host(2);
        assert_eq!(desk.promote_fifo_host(open.books()), None);
        assert_eq!(desk.host_seat(), None);
        assert_eq!(open.books().host_seat(), None);
    }
}
