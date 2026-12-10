use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use tokio::net::TcpListener;
use tonic::Request;

use df_battle_hand::wire::HandView;
use df_battlefield::wire::BattleView;
use df_protocol::battle::battle_service_server::BattleService;
use df_protocol::battle::{WatchBattleRequest, WatchHandRequest};

use crate::catalog::LevelCatalog;
use crate::catalog_tests::catalog_directory;
use crate::grpc::{BattleGrpcService, GRPC_PATH};
use crate::hand::seats::OpenSeats;
use crate::routes::{BattleHost, BattleSettings, play_router};

const ENCOUNTER: &str = r#"return {
    { id = "hero", name = "Hero", side = "heroes", col = 0, row = 0 },
    { id = "goblin", name = "Goblin", side = "enemies", col = 6, row = 0 },
}"#;

const TURNS: &str = r#"local turns = {}
local index = {}
function turns.start(encounter)
    local order = {}
    for _, spec in ipairs(encounter) do
        local entity = ecs.spawn()
        ecs.set(entity, "Combatant", { id = spec.id, name = spec.name, side = spec.side,
            kind = spec.id, size = "medium" })
        ecs.set(entity, "Position", { col = spec.col, row = spec.row })
        ecs.set(entity, "Health", { hp = 7, max = 7, temp = 0 })
        index[spec.id] = entity
        order[#order + 1] = spec.id
    end
    ecs.set_resource("battle.turn", { round = 1, order = order, index = 1, active = "hero" })
    ecs.set_resource("battle.state", { phase = "running" })
end
function turns.tick()
    local turn = ecs.get_resource("battle.turn")
    if turn.active == "hero" then
        local hero = index["hero"]
        local at = ecs.get(hero, "Position")
        local from = { col = at.col, row = at.row }
        at.col = at.col + 1
        ecs.set(hero, "Position", at)
        host.event("move", { who = "hero", from = from, to = { col = at.col, row = at.row },
            cost_ft = 5 })
    end
    turn.active = turn.active == "hero" and "goblin" or "hero"
    ecs.set_resource("battle.turn", turn)
end
return turns"#;

const LEVEL: &str = "aaaaaaaa";

fn write_file(directory: &Path, file: &str, text: &str) {
    let path = directory.join(file);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("folder");
    std::fs::write(path, text).expect("written");
}

fn test_host() -> (Arc<BattleHost>, [tempfile::TempDir; 3]) {
    let levels = catalog_directory();
    let package = tempfile::tempdir().expect("temporary folder");
    let assets = tempfile::tempdir().expect("temporary folder");
    write_file(assets.path(), "scripts/encounter.lua", ENCOUNTER);
    write_file(assets.path(), "scripts/turns.lua", TURNS);
    let catalog = LevelCatalog::load(levels.path()).expect("a catalog");
    let settings = BattleSettings {
        assets_directory: assets.path().to_owned(),
        seed: 1,
        tick: Duration::from_secs(60),
        preset: None,
        party: None,
        replays_directory: package.path().join("replays"),
    };
    let host = Arc::new(BattleHost::new(
        catalog,
        settings,
        package.path().to_owned(),
        Vec::new(),
        Arc::new(OpenSeats),
    ));
    (host, [levels, package, assets])
}

#[tokio::test]
async fn watch_battle_and_watch_hand_push_initial_and_updated_snapshots() {
    let (host, _folders) = test_host();
    // Start, pause, and reset so paced_ticks cannot race the deterministic step assertion.
    host.start(LEVEL, Vec::new()).await.expect("start battle");
    let arena = host.running(LEVEL).await.expect("arena started");
    arena.set_paused(Some(true));
    arena.reset().await.expect("reset battle");

    let service = BattleGrpcService::new(Arc::downgrade(&host));

    let mut battle_stream = service
        .watch_battle(Request::new(WatchBattleRequest {
            level: LEVEL.to_owned(),
        }))
        .await
        .expect("watch_battle opens")
        .into_inner();

    let mut hand_stream = service
        .watch_hand(Request::new(WatchHandRequest {
            level: LEVEL.to_owned(),
            actor_id: "hero".to_owned(),
        }))
        .await
        .expect("watch_hand opens")
        .into_inner();

    let initial_battle = tokio::time::timeout(Duration::from_secs(2), battle_stream.next())
        .await
        .expect("initial battle snapshot arrives immediately")
        .expect("battle stream open")
        .expect("battle snapshot ok");
    let initial_battle_view: BattleView =
        serde_json::from_slice(&initial_battle.battle_view_json).expect("valid BattleView JSON");
    assert_eq!(initial_battle_view.level, LEVEL);
    assert_eq!(initial_battle_view.active.as_deref(), Some("hero"));
    let hero_col_before = initial_battle_view
        .combatants
        .iter()
        .find(|c| c.id == "hero")
        .expect("hero present")
        .col;
    assert_eq!(hero_col_before, 0);

    let initial_hand = tokio::time::timeout(Duration::from_secs(2), hand_stream.next())
        .await
        .expect("initial hand snapshot arrives immediately")
        .expect("hand stream open")
        .expect("hand snapshot ok");
    let initial_hand_view: HandView =
        serde_json::from_slice(&initial_hand.hand_view_json).expect("valid HandView JSON");
    assert_eq!(initial_hand_view.level, LEVEL);
    assert_eq!(
        initial_hand_view.turn.as_ref().map(|t| t.id.as_str()),
        Some("hero")
    );

    // Mutate battle state: step one turn (hero moves east from col 0 -> 1, active becomes goblin).
    arena.step().await.expect("step succeeds");

    let updated_battle = tokio::time::timeout(Duration::from_secs(2), battle_stream.next())
        .await
        .expect("updated battle snapshot pushed immediately")
        .expect("battle stream open")
        .expect("battle snapshot ok");
    assert!(
        updated_battle.version > initial_battle.version,
        "version must advance monotonically ({} -> {})",
        initial_battle.version,
        updated_battle.version
    );
    let updated_battle_view: BattleView =
        serde_json::from_slice(&updated_battle.battle_view_json).expect("valid BattleView JSON");
    assert_eq!(updated_battle_view.active.as_deref(), Some("goblin"));
    let hero_col_after = updated_battle_view
        .combatants
        .iter()
        .find(|c| c.id == "hero")
        .expect("hero present")
        .col;
    assert_eq!(hero_col_after, 1);

    let updated_hand = tokio::time::timeout(Duration::from_secs(2), hand_stream.next())
        .await
        .expect("updated hand snapshot pushed immediately")
        .expect("hand stream open")
        .expect("hand snapshot ok");
    assert!(
        updated_hand.version > initial_hand.version,
        "hand version must advance monotonically ({} -> {})",
        initial_hand.version,
        updated_hand.version
    );
    let updated_hand_view: HandView =
        serde_json::from_slice(&updated_hand.hand_view_json).expect("valid HandView JSON");
    assert_eq!(
        updated_hand_view.turn.as_ref().map(|t| t.id.as_str()),
        Some("goblin")
    );
}

#[tokio::test]
async fn grpc_websocket_route_is_mounted_on_play_router() {
    let (host, _folders) = test_host();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("addr");
    let router = play_router(host);
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    // A plain HTTP GET without WebSocket upgrade headers must reach the route (400/426, not 404).
    let (status, _, _) = crate::routes_tests::request(address, "GET", GRPC_PATH).await;
    assert_ne!(status, 404, "{GRPC_PATH} must be mounted on play_router");
}

#[test]
fn grpc_websocket_origin_guard_blocks_cswsh_and_allows_same_origin() {
    use axum::http::{HeaderMap, HeaderValue, header};

    // Native / non-browser client omitting Origin is allowed.
    assert!(crate::grpc::ws_origin_allowed(&HeaderMap::new()));

    // Same-origin HTTP with explicit port.
    let mut same = HeaderMap::new();
    same.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7892"));
    same.insert(
        header::ORIGIN,
        HeaderValue::from_static("http://127.0.0.1:7892"),
    );
    assert!(crate::grpc::ws_origin_allowed(&same));

    // Same-origin HTTPS with implicit default port 443.
    let mut https_same = HeaderMap::new();
    https_same.insert(header::HOST, HeaderValue::from_static("dungeonflux.com"));
    https_same.insert(
        header::ORIGIN,
        HeaderValue::from_static("https://dungeonflux.com"),
    );
    assert!(crate::grpc::ws_origin_allowed(&https_same));

    // Cross-origin browser attempt is refused.
    let mut cross = HeaderMap::new();
    cross.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7892"));
    cross.insert(
        header::ORIGIN,
        HeaderValue::from_static("https://evil.example"),
    );
    assert!(!crate::grpc::ws_origin_allowed(&cross));

    // Null origin is refused.
    let mut null_origin = HeaderMap::new();
    null_origin.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7892"));
    null_origin.insert(header::ORIGIN, HeaderValue::from_static("null"));
    assert!(!crate::grpc::ws_origin_allowed(&null_origin));

    // Scheme downgrade: http Origin with X-Forwarded-Proto: https is refused.
    let mut scheme_downgrade = HeaderMap::new();
    scheme_downgrade.insert(header::HOST, HeaderValue::from_static("dungeonflux.com"));
    scheme_downgrade.insert(
        header::ORIGIN,
        HeaderValue::from_static("http://dungeonflux.com"),
    );
    scheme_downgrade.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    assert!(!crate::grpc::ws_origin_allowed(&scheme_downgrade));

    // Matching https Origin with X-Forwarded-Proto: https is allowed.
    let mut scheme_match = HeaderMap::new();
    scheme_match.insert(header::HOST, HeaderValue::from_static("dungeonflux.com"));
    scheme_match.insert(
        header::ORIGIN,
        HeaderValue::from_static("https://dungeonflux.com"),
    );
    scheme_match.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    assert!(crate::grpc::ws_origin_allowed(&scheme_match));

    // Explicit port mismatch against Origin default port is refused.
    let mut port_mismatch = HeaderMap::new();
    port_mismatch.insert(header::HOST, HeaderValue::from_static("dungeonflux.com:80"));
    port_mismatch.insert(
        header::ORIGIN,
        HeaderValue::from_static("https://dungeonflux.com"),
    );
    assert!(!crate::grpc::ws_origin_allowed(&port_mismatch));

    // Cross-site Sec-Fetch-Site is refused even without Origin.
    let mut cross_site = HeaderMap::new();
    cross_site.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
    assert!(!crate::grpc::ws_origin_allowed(&cross_site));
}

#[tokio::test]
async fn watch_hand_enforces_signed_seat_grants_and_blocks_cross_hero_or_empty() {
    use crate::hand::seats::{BATTLE_SEAT_GRANT_HEADER, SignedBattleSeats, sign_battle_seat_grant};
    use axum::http::HeaderValue;

    const SECRET: &str = "0123456789abcdef-watch-hand-secret";
    let levels = catalog_directory();
    let package = tempfile::tempdir().expect("temporary folder");
    let assets = tempfile::tempdir().expect("temporary folder");
    write_file(assets.path(), "scripts/encounter.lua", ENCOUNTER);
    write_file(assets.path(), "scripts/turns.lua", TURNS);
    let catalog = LevelCatalog::load(levels.path()).expect("a catalog");
    let settings = BattleSettings {
        assets_directory: assets.path().to_owned(),
        seed: 1,
        tick: Duration::from_secs(60),
        preset: None,
        party: None,
        replays_directory: package.path().join("replays"),
    };
    let host = Arc::new(BattleHost::new(
        catalog,
        settings,
        package.path().to_owned(),
        Vec::new(),
        Arc::new(SignedBattleSeats::new(Some(SECRET))),
    ));
    host.start(LEVEL, Vec::new()).await.expect("start battle");

    // Unauthenticated WatchHand (both named hero and empty actor_id) is denied.
    let unauthed = BattleGrpcService::new(Arc::downgrade(&host));
    let err = unauthed
        .watch_hand(Request::new(WatchHandRequest {
            level: LEVEL.to_owned(),
            actor_id: "hero".to_owned(),
        }))
        .await
        .err()
        .expect("unauthenticated named watch_hand must fail");
    assert_eq!(err.code(), tonic::Code::PermissionDenied);

    let err = unauthed
        .watch_hand(Request::new(WatchHandRequest {
            level: LEVEL.to_owned(),
            actor_id: String::new(),
        }))
        .await
        .err()
        .expect("unauthenticated empty actor_id watch_hand must fail");
    assert_eq!(err.code(), tonic::Code::PermissionDenied);

    // Upgrade-bound grant for "hero" allows "hero", rejects "goblin" and empty actor_id.
    let grant = sign_battle_seat_grant(SECRET, 1, "hero", u64::MAX).expect("grant");
    let bound = BattleGrpcService::with_upgrade_seat_grant(
        Arc::downgrade(&host),
        Some(HeaderValue::from_str(&grant).expect("header")),
    );
    assert!(
        bound
            .watch_hand(Request::new(WatchHandRequest {
                level: LEVEL.to_owned(),
                actor_id: "hero".to_owned(),
            }))
            .await
            .is_ok()
    );
    let cross = bound
        .watch_hand(Request::new(WatchHandRequest {
            level: LEVEL.to_owned(),
            actor_id: "goblin".to_owned(),
        }))
        .await
        .err()
        .expect("cross-hero watch_hand must fail");
    assert_eq!(cross.code(), tonic::Code::PermissionDenied);

    // Metadata-carried grant also works when no upgrade header was attached.
    let mut meta_req = Request::new(WatchHandRequest {
        level: LEVEL.to_owned(),
        actor_id: "hero".to_owned(),
    });
    meta_req
        .metadata_mut()
        .insert(BATTLE_SEAT_GRANT_HEADER, grant.parse().expect("meta"));
    assert!(unauthed.watch_hand(meta_req).await.is_ok());

    // Level-scoped grant for LEVEL is rejected on another level, and non-host WatchBattle /
    // WatchHand never lazily spawns an unstarted arena.
    use crate::hand::seats::{BATTLE_ROLE_DISPLAY, sign_battle_seat_grant_for_level};
    let scoped =
        sign_battle_seat_grant_for_level(SECRET, 1, "hero", LEVEL, u64::MAX).expect("scoped");
    let scoped_svc = BattleGrpcService::with_upgrade_seat_grant(
        Arc::downgrade(&host),
        Some(HeaderValue::from_str(&scoped).expect("header")),
    );
    let cross_level = scoped_svc
        .watch_hand(Request::new(WatchHandRequest {
            level: "bbbbbbbb".to_owned(),
            actor_id: "hero".to_owned(),
        }))
        .await
        .err()
        .expect("grant for LEVEL must be rejected on bbbbbbbb");
    assert_eq!(cross_level.code(), tonic::Code::PermissionDenied);

    let disp_other =
        sign_battle_seat_grant_for_level(SECRET, 0, BATTLE_ROLE_DISPLAY, "bbbbbbbb", u64::MAX)
            .expect("disp");
    let disp_svc = BattleGrpcService::with_upgrade_seat_grant(
        Arc::downgrade(&host),
        Some(HeaderValue::from_str(&disp_other).expect("header")),
    );
    let not_started = disp_svc
        .watch_battle(Request::new(WatchBattleRequest {
            level: "bbbbbbbb".to_owned(),
        }))
        .await
        .err()
        .expect("non-host watch_battle must not lazily spawn unstarted arena");
    assert_eq!(not_started.code(), tonic::Code::NotFound);
    assert!(host.running("bbbbbbbb").await.is_none());
}

#[tokio::test]
async fn grpc_active_tunnel_semaphore_enforces_limit_and_releases_on_drop() {
    let (host, _folders) = test_host();
    let mut permits = Vec::new();
    for _ in 0..crate::grpc::MAX_ACTIVE_GRPC_TUNNELS {
        permits.push(
            host.try_acquire_grpc_tunnel()
                .expect("permit available within limit"),
        );
    }
    assert!(
        host.try_acquire_grpc_tunnel().is_none(),
        "must reject tunnels past MAX_ACTIVE_GRPC_TUNNELS"
    );
    permits.pop();
    assert!(
        host.try_acquire_grpc_tunnel().is_some(),
        "dropping a tunnel must release its slot"
    );
}

#[test]
fn grpc_origin_guard_uses_rightmost_forwarded_proto_and_rejects_malformed_or_non_ascii() {
    use axum::http::{HeaderMap, HeaderValue, header};

    // Client-spoofed leftmost `http` + proxy-appended rightmost `https`: http Origin rejected!
    let mut spoofed = HeaderMap::new();
    spoofed.insert(header::HOST, HeaderValue::from_static("dungeonflux.com"));
    spoofed.insert(
        header::ORIGIN,
        HeaderValue::from_static("http://dungeonflux.com"),
    );
    spoofed.insert("x-forwarded-proto", HeaderValue::from_static("http, https"));
    assert!(!crate::grpc::ws_origin_allowed(&spoofed));

    // Same rightmost `https` with matching https Origin is accepted.
    spoofed.insert(
        header::ORIGIN,
        HeaderValue::from_static("https://dungeonflux.com"),
    );
    assert!(crate::grpc::ws_origin_allowed(&spoofed));

    // Repeated X-Forwarded-Proto headers: rightmost header wins.
    let mut multi_proto = HeaderMap::new();
    multi_proto.insert(header::HOST, HeaderValue::from_static("dungeonflux.com"));
    multi_proto.insert(
        header::ORIGIN,
        HeaderValue::from_static("http://dungeonflux.com"),
    );
    multi_proto.append("x-forwarded-proto", HeaderValue::from_static("http"));
    multi_proto.append("x-forwarded-proto", HeaderValue::from_static("https"));
    assert!(!crate::grpc::ws_origin_allowed(&multi_proto));

    // Malformed Origin with `/`, `?`, `#`, or `@` must be rejected.
    for bad_origin in [
        "https://dungeonflux.com/",
        "https://dungeonflux.com?foo=bar",
        "https://dungeonflux.com#frag",
        "https://evil.example@dungeonflux.com",
    ] {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("dungeonflux.com"));
        h.insert(
            header::ORIGIN,
            HeaderValue::from_str(bad_origin).expect("header"),
        );
        assert!(
            !crate::grpc::ws_origin_allowed(&h),
            "malformed Origin {bad_origin:?} must be refused"
        );
    }

    // Non-ASCII Origin or Sec-Fetch-Site must fail closed.
    let non_ascii = HeaderValue::from_bytes(b"https://dungeonflux.com\xff").expect("bytes");
    let mut bad_o = HeaderMap::new();
    bad_o.insert(header::HOST, HeaderValue::from_static("dungeonflux.com"));
    bad_o.insert(header::ORIGIN, non_ascii);
    assert!(!crate::grpc::ws_origin_allowed(&bad_o));

    let mut bad_sfs = HeaderMap::new();
    bad_sfs.insert(
        "sec-fetch-site",
        HeaderValue::from_bytes(b"same-origin\xff").expect("bytes"),
    );
    assert!(!crate::grpc::ws_origin_allowed(&bad_sfs));
}

#[tokio::test]
async fn grpc_per_key_tunnel_cap_and_unauthed_ws_upgrade_rejection_protect_slots() {
    use crate::hand::seats::{SignedBattleSeats, sign_battle_seat_grant};

    const SECRET: &str = "0123456789abcdef-tunnel-cap-secret";
    let (host, _folders) = test_host();
    let mut key_a = Vec::new();
    for _ in 0..crate::grpc::MAX_ACTIVE_GRPC_TUNNELS_PER_KEY {
        key_a.push(
            host.try_acquire_grpc_tunnel_for("grant:v1.1.hero")
                .expect("within per-key limit"),
        );
    }
    assert!(
        host.try_acquire_grpc_tunnel_for("grant:v1.1.hero")
            .is_none(),
        "must reject tunnels past per-key limit"
    );
    // A distinct key can still acquire its own tunnel slot.
    let key_b = host
        .try_acquire_grpc_tunnel_for("grant:v1.2.other")
        .expect("separate key has its own budget");
    drop(key_b);
    key_a.pop();
    assert!(
        host.try_acquire_grpc_tunnel_for("grant:v1.1.hero")
            .is_some(),
        "dropping a per-key permit frees its slot"
    );
    drop(key_a);

    // Under SignedBattleSeats, unauthenticated WebSocket upgrade gets 403 before taking a slot.
    let levels = catalog_directory();
    let package = tempfile::tempdir().expect("tmp");
    let assets = tempfile::tempdir().expect("tmp");
    write_file(assets.path(), "scripts/encounter.lua", ENCOUNTER);
    write_file(assets.path(), "scripts/turns.lua", TURNS);
    let catalog = LevelCatalog::load(levels.path()).expect("catalog");
    let settings = BattleSettings {
        assets_directory: assets.path().to_owned(),
        seed: 1,
        tick: Duration::from_secs(60),
        preset: None,
        party: None,
        replays_directory: package.path().join("replays"),
    };
    let signed_host = Arc::new(BattleHost::new(
        catalog,
        settings,
        package.path().to_owned(),
        Vec::new(),
        Arc::new(SignedBattleSeats::new(Some(SECRET))),
    ));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("addr");
    let router = play_router(Arc::clone(&signed_host));
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    // Send a valid WebSocket upgrade request WITHOUT a seat grant header -> 403 Forbidden.
    let mut stream = tokio::net::TcpStream::connect(address)
        .await
        .expect("connect");
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let raw = format!(
        "GET {GRPC_PATH} HTTP/1.1\r\n\
         Host: localhost\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(raw.as_bytes()).await.expect("write");
    let mut resp = [0u8; 256];
    let n = stream.read(&mut resp).await.expect("read");
    let head = String::from_utf8_lossy(&resp[..n]);
    assert!(head.starts_with("HTTP/1.1 403"), "expected 403, got {head}");
    let _ = sign_battle_seat_grant(SECRET, 1, "hero", u64::MAX);
}

#[tokio::test]
async fn watch_hand_and_watch_battle_enforce_auth_and_recheck_grant_expiry_on_push() {
    use crate::hand::seats::{BATTLE_ROLE_DISPLAY, SignedBattleSeats, sign_battle_seat_grant};
    use axum::http::HeaderValue;
    use std::time::{SystemTime, UNIX_EPOCH};

    const SECRET: &str = "0123456789abcdef-expiry-stream-secret";
    let levels = catalog_directory();
    let package = tempfile::tempdir().expect("tmp");
    let assets = tempfile::tempdir().expect("tmp");
    write_file(assets.path(), "scripts/encounter.lua", ENCOUNTER);
    write_file(assets.path(), "scripts/turns.lua", TURNS);
    let catalog = LevelCatalog::load(levels.path()).expect("catalog");
    let settings = BattleSettings {
        assets_directory: assets.path().to_owned(),
        seed: 1,
        tick: Duration::from_secs(60),
        preset: None,
        party: None,
        replays_directory: package.path().join("replays"),
    };
    let host = Arc::new(BattleHost::new(
        catalog,
        settings,
        package.path().to_owned(),
        Vec::new(),
        Arc::new(SignedBattleSeats::new(Some(SECRET))),
    ));
    host.start(LEVEL, Vec::new()).await.expect("start battle");
    let arena = host.running(LEVEL).await.expect("arena");
    arena.set_paused(Some(true));
    arena.reset().await.expect("reset");

    // Unauthenticated WatchBattle is rejected under SignedBattleSeats.
    let unauthed = BattleGrpcService::new(Arc::downgrade(&host));
    let err = unauthed
        .watch_battle(Request::new(WatchBattleRequest {
            level: LEVEL.to_owned(),
        }))
        .await
        .err()
        .expect("unauthenticated watch_battle must fail");
    assert_eq!(err.code(), tonic::Code::PermissionDenied);

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    let short_hero = sign_battle_seat_grant(SECRET, 1, "hero", now_ms + 150).expect("hero grant");
    let short_display =
        sign_battle_seat_grant(SECRET, 0, BATTLE_ROLE_DISPLAY, now_ms + 150).expect("disp grant");

    let hand_svc = BattleGrpcService::with_upgrade_seat_grant(
        Arc::downgrade(&host),
        Some(HeaderValue::from_str(&short_hero).expect("header")),
    );
    let battle_svc = BattleGrpcService::with_upgrade_seat_grant(
        Arc::downgrade(&host),
        Some(HeaderValue::from_str(&short_display).expect("header")),
    );

    let mut hand_stream = hand_svc
        .watch_hand(Request::new(WatchHandRequest {
            level: LEVEL.to_owned(),
            actor_id: "hero".to_owned(),
        }))
        .await
        .expect("initial hand open")
        .into_inner();
    let mut battle_stream = battle_svc
        .watch_battle(Request::new(WatchBattleRequest {
            level: LEVEL.to_owned(),
        }))
        .await
        .expect("initial battle open")
        .into_inner();

    // Initial snapshots arrive while grants are still valid.
    assert!(hand_stream.next().await.expect("item").is_ok());
    assert!(battle_stream.next().await.expect("item").is_ok());

    // Wait past expiry, then mutate state to trigger push re-check.
    tokio::time::sleep(Duration::from_millis(220)).await;
    arena.step().await.expect("step");

    let hand_next = tokio::time::timeout(Duration::from_secs(2), hand_stream.next())
        .await
        .expect("hand push arrives")
        .expect("stream yields error");
    assert_eq!(
        hand_next.expect_err("must fail after expiry").code(),
        tonic::Code::PermissionDenied
    );
    assert!(
        hand_stream.next().await.is_none(),
        "stream must terminate cleanly after permission denied"
    );

    let battle_next = tokio::time::timeout(Duration::from_secs(2), battle_stream.next())
        .await
        .expect("battle push arrives")
        .expect("stream yields error");
    assert_eq!(
        battle_next.expect_err("must fail after expiry").code(),
        tonic::Code::PermissionDenied
    );
    assert!(
        battle_stream.next().await.is_none(),
        "battle stream must terminate cleanly after permission denied"
    );
}
