use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use df_battlefield::wire::{BattleView, DevReply, GridSource, LevelList};

use crate::catalog::LevelCatalog;
use crate::catalog_tests::catalog_directory;
use crate::hand::seats::{
    BATTLE_ROLE_DISPLAY, BATTLE_ROLE_HOST, BATTLE_ROLE_SEAT, BATTLE_SEAT_GRANT_HEADER, HeroSeats,
    OpenSeats, SignedBattleSeats, sign_battle_seat_grant,
};
use crate::routes::{BattleHost, BattleHostError, BattleOutcome, BattleSettings, play_router};
use crate::serve::dev_server_router;

/// Scripts for the runtime's protocol: two combatants taking turns; on the hero's turn it steps
/// east.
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
            kind = spec.id,
            size = "medium" })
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

fn write(directory: &Path, file: &str, text: &str) {
    let path = directory.join(file);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("folder");
    std::fs::write(path, text).expect("written");
}

/// A host over the test catalog and scripts on a free loopback port, with the development routes;
/// ticks every `tick`.
async fn serve(tick: Duration) -> (std::net::SocketAddr, [tempfile::TempDir; 3]) {
    let (host, folders) = host(tick, TURNS);
    (listen(dev_server_router(Arc::new(host))).await, folders)
}

async fn listen(router: axum::Router) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("an address");
    tokio::spawn(async move { axum::serve(listener, router).await });
    address
}

/// A host over the test catalog with `turns` as its turn script; ticks every `tick`.
fn host(tick: Duration, turns: &str) -> (BattleHost, [tempfile::TempDir; 3]) {
    host_with_seats(tick, turns, Arc::new(OpenSeats))
}

/// A host over the test catalog with custom `seats` and `turns` script; ticks every `tick`.
fn host_with_seats(
    tick: Duration,
    turns: &str,
    seats: Arc<dyn HeroSeats>,
) -> (BattleHost, [tempfile::TempDir; 3]) {
    let levels = catalog_directory();
    let package = tempfile::tempdir().expect("temporary folder");
    write(package.path(), "index.html", "<!doctype html>page");
    write(package.path(), "df_battlefield_bg.wasm", "\0asm");
    let assets = tempfile::tempdir().expect("temporary folder");
    write(assets.path(), "scripts/encounter.lua", ENCOUNTER);
    write(assets.path(), "scripts/turns.lua", turns);
    let catalog = LevelCatalog::load(levels.path()).expect("a catalog");
    let settings = BattleSettings {
        assets_directory: assets.path().to_owned(),
        seed: 1,
        tick,
        preset: None,
        party: None,
        replays_directory: package.path().join("replays"),
    };
    let host = BattleHost::new(
        catalog,
        settings,
        package.path().to_owned(),
        Vec::new(),
        seats,
    );
    (host, [levels, package, assets])
}

/// The status, content type and body of `method path`.
pub(crate) async fn request(
    address: std::net::SocketAddr,
    method: &str,
    path: &str,
) -> (u16, String, Vec<u8>) {
    let mut stream = TcpStream::connect(address).await.expect("connected");
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\
         Connection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.expect("sent");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.expect("read");
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("a header end");
    let head = String::from_utf8_lossy(&response[..split]).to_string();
    let status = head[9..12].parse().expect("a status");
    let content_type = head
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-type: ")
                .map(str::to_owned)
        })
        .unwrap_or_default();
    (status, content_type, response[split + 4..].to_vec())
}

async fn get(address: std::net::SocketAddr, path: &str) -> (u16, String, Vec<u8>) {
    request(address, "GET", path).await
}

async fn state(address: std::net::SocketAddr) -> BattleView {
    let (status, content_type, body) = get(address, "/battle/state/aaaaaaaa").await;
    assert_eq!(
        (status, content_type.as_str()),
        (200, "application/json"),
        "{}",
        String::from_utf8_lossy(&body)
    );
    serde_json::from_slice(&body).expect("a battle view")
}

fn hero_col(view: &BattleView) -> u16 {
    view.combatants
        .iter()
        .find(|combatant| combatant.id == "hero")
        .map(|hero| hero.col)
        .expect("the hero")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_page_package_levels_and_level_files_are_served() {
    let (address, _folders) = serve(Duration::from_secs(3600)).await;
    let (status, content_type, body) = get(address, "/").await;
    assert_eq!(
        (status, content_type.as_str()),
        (200, "text/html; charset=utf-8")
    );
    assert_eq!(body, b"<!doctype html>page");
    let (status, content_type, _) = get(address, "/pkg/df_battlefield_bg.wasm").await;
    assert_eq!((status, content_type.as_str()), (200, "application/wasm"));
    assert_eq!(get(address, "/pkg/missing.js").await.0, 404);

    let (status, _, body) = get(address, "/battle/levels.json").await;
    assert_eq!(status, 200);
    let list: LevelList = serde_json::from_slice(&body).expect("a level list");
    let ids: Vec<&str> = list.levels.iter().map(|level| level.id.as_str()).collect();
    assert_eq!(ids, ["aaaaaaaa", "bbbbbbbb"]);

    let (status, content_type, body) = get(address, "/battle/levels/aaaaaaaa/means_l.webp").await;
    assert_eq!(
        (status, content_type.as_str(), body.as_slice()),
        (200, "image/webp", &b"bytes"[..])
    );
    assert_eq!(
        get(address, "/battle/levels/aaaaaaaa/missing.webp").await.0,
        404
    );
    assert_eq!(
        get(address, "/battle/levels/cccccccc/meta.json").await.0,
        404
    );
    assert_eq!(get(address, "/battle/levels/aaaaaaaa/.hidden").await.0, 400);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_state_request_starts_the_scripted_battle() {
    let (address, _folders) = serve(Duration::from_secs(3600)).await;
    let view = state(address).await;
    assert_eq!(view.level, "aaaaaaaa");
    // No voxels in the test level: a flat grid over its 10 m bounds.
    assert_eq!(view.grid.source, GridSource::Flat);
    assert_eq!((view.grid.cols, view.grid.rows), (7, 7));
    assert_eq!(view.phase, "running");
    assert_eq!(view.combatants.len(), 2);
    assert_eq!(view.active.as_deref(), Some("hero"));
    assert_eq!(
        (view.script_error, view.paused, view.tick_ms),
        (None, false, 3_600_000)
    );
    assert_eq!(get(address, "/battle/state/cccccccc").await.0, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn step_pause_and_reset_drive_the_battle() {
    let (address, _folders) = serve(Duration::from_secs(3600)).await;
    // The paced loop's first tick runs at once.
    let start = hero_col(&state(address).await);
    let (status, _, body) = request(address, "POST", "/dev/battle/step?level=aaaaaaaa").await;
    assert_eq!(status, 200);
    let reply: DevReply = serde_json::from_slice(&body).expect("a reply");
    assert_eq!(
        (reply.levels, reply.errors),
        (vec!["aaaaaaaa".to_owned()], vec![])
    );
    let stepped = state(address).await;
    assert!(hero_col(&stepped) > start, "a step moves the hero");
    assert_eq!(
        stepped.feed.last().map(|line| line.kind.as_str()),
        Some("move")
    );

    let (_, _, body) = request(address, "POST", "/dev/battle/pause?level=aaaaaaaa").await;
    let reply: DevReply = serde_json::from_slice(&body).expect("a reply");
    assert!(reply.paused);
    assert!(state(address).await.paused);
    let (_, _, body) = request(address, "POST", "/dev/battle/pause?paused=false").await;
    let reply: DevReply = serde_json::from_slice(&body).expect("a reply");
    assert!(
        !reply.paused,
        "without a level the pause reaches every running battle"
    );

    let (status, _, _) = request(address, "POST", "/dev/battle/reset?level=aaaaaaaa").await;
    assert_eq!(status, 200);
    assert_eq!(hero_col(&state(address).await), 0, "a reset starts again");
    assert_eq!(
        request(address, "POST", "/dev/battle/reset?level=cccccccc")
            .await
            .0,
        404
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn paced_ticks_advance_the_battle_until_paused() {
    let (address, _folders) = serve(Duration::from_millis(20)).await;
    let first = hero_col(&state(address).await);
    let mut moved = first;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        moved = hero_col(&state(address).await);
        if moved > first + 1 {
            break;
        }
    }
    assert!(
        moved > first + 1,
        "ticks moved the hero from {first} to {moved}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_play_routes_serve_the_battle_without_the_development_controls() {
    let (host, _folders) = host(Duration::from_secs(3600), TURNS);
    let address = listen(play_router(Arc::new(host))).await;
    assert_eq!(state(address).await.level, "aaaaaaaa");
    for control in ["step", "pause", "reset", "resume", "load"] {
        let path = format!("/dev/battle/{control}?level=aaaaaaaa");
        assert_eq!(request(address, "POST", &path).await.0, 404, "{path}");
    }
    assert_eq!(get(address, "/dev/battle/replays").await.0, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_table_starts_reads_and_stops_a_battle() {
    // The hero's second step ends the battle in the heroes' favour.
    let turns = TURNS.replace(
        "    turn.active = turn.active",
        r#"    if turn.active == "hero" and ecs.get(index["hero"], "Position").col == 2 then
        ecs.set_resource("battle.state",
            { phase = "ended", winner = "heroes", reason = "enemies_defeated" })
    end
    turn.active = turn.active"#,
    );
    let (host, _folders) = host(Duration::from_millis(10), &turns);
    assert_eq!(
        (host.outcome(LEVEL).await.ok(), host.stop(LEVEL).await),
        (Some(None), false)
    );
    assert!(matches!(
        host.start("cccccccc", Vec::new()).await,
        Err(BattleHostError::UnknownLevel)
    ));

    host.start(LEVEL, Vec::new()).await.expect("started");
    let mut outcome = None;
    for _ in 0..500 {
        outcome = host.outcome(LEVEL).await.expect("an outcome");
        if outcome.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        outcome,
        Some(BattleOutcome {
            winner: "heroes".to_owned(),
            reason: "enemies_defeated".to_owned(),
            round: 1,
        })
    );
    let events = host.events(LEVEL, 0).await.expect("events");
    assert!(
        events.iter().any(|event| event.name == "move"),
        "{events:?}"
    );
    let last = events.last().map(|event| event.seq).expect("a last event");
    assert!(host.events(LEVEL, last).await.expect("events").is_empty());

    assert!(host.stop(LEVEL).await);
    assert_eq!(host.outcome(LEVEL).await.expect("no battle"), None);
    assert!(host.events(LEVEL, 0).await.expect("no battle").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn mutating_endpoints_reject_cross_origin_and_simple_form_csrf_requests() {
    let (address, _folders) = serve(Duration::from_secs(3600)).await;

    // Cross-origin POST to play_router gauntlet advance must be rejected with 403 Forbidden.
    let mut stream = TcpStream::connect(address).await.expect("connected");
    let raw = "POST /battle/gauntlet/aaaaaaaa/next HTTP/1.1\r\n\
               Host: localhost\r\n\
               Origin: https://evil.example\r\n\
               Content-Length: 0\r\n\
               Connection: close\r\n\r\n";
    stream.write_all(raw.as_bytes()).await.expect("sent");
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await.expect("read");
    let status: u16 = String::from_utf8_lossy(&resp[9..12])
        .parse()
        .expect("status");
    assert_eq!(status, 403, "cross-origin POST must return 403");

    // Cross-origin form POST without Origin/Sec-Fetch-Site must be rejected with 403 Forbidden.
    let mut stream = TcpStream::connect(address).await.expect("connected");
    let raw = "POST /battle/gauntlet/aaaaaaaa/next HTTP/1.1\r\n\
               Host: localhost\r\n\
               Content-Type: application/x-www-form-urlencoded\r\n\
               Content-Length: 3\r\n\
               Connection: close\r\n\r\na=1";
    stream.write_all(raw.as_bytes()).await.expect("sent");
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await.expect("read");
    let status: u16 = String::from_utf8_lossy(&resp[9..12])
        .parse()
        .expect("status");
    assert_eq!(status, 403, "unverified form POST must return 403");

    // Same-origin POST with matching Origin and Host passes the CSRF guard (reaches route: 404
    // since no gauntlet is running, not 403).
    let mut stream = TcpStream::connect(address).await.expect("connected");
    let raw = "POST /battle/gauntlet/aaaaaaaa/next HTTP/1.1\r\n\
               Host: localhost:7890\r\n\
               Origin: http://localhost:7890\r\n\
               Sec-Fetch-Site: same-origin\r\n\
               Content-Length: 0\r\n\
               Connection: close\r\n\r\n";
    stream.write_all(raw.as_bytes()).await.expect("sent");
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await.expect("read");
    let status: u16 = String::from_utf8_lossy(&resp[9..12])
        .parse()
        .expect("status");
    assert_ne!(status, 403, "same-origin POST must pass CSRF guard");
}

#[test]
fn battle_csp_omits_unsafe_inline_in_script_src_and_sanitizes_log_tokens() {
    let script_src = crate::routes::BATTLE_CSP
        .split(';')
        .map(str::trim)
        .find(|directive| directive.starts_with("script-src"))
        .expect("script-src directive present");
    assert!(
        !script_src.contains("'unsafe-inline'"),
        "script-src must not allow 'unsafe-inline': {script_src}"
    );
    assert!(script_src.contains("'self'"));
    assert!(script_src.contains("'wasm-unsafe-eval'"));

    let injected = "lvl\r\nFAKE op=999 seat=1 ms=0";
    let safe = crate::routes::sanitize_log_token(injected);
    assert!(!safe.contains('\r'));
    assert!(!safe.contains('\n'));
    assert!(!safe.contains(' '));
    assert!(!safe.contains('='));
    assert_eq!(safe, "lvl__FAKE_op_999_seat_1_ms_0");
}

async fn request_with_grant(
    address: std::net::SocketAddr,
    method: &str,
    path: &str,
    body: &str,
    grant: Option<&str>,
) -> u16 {
    let mut stream = TcpStream::connect(address).await.expect("connected");
    let grant_line = grant.map_or_else(String::new, |token| {
        format!("{BATTLE_SEAT_GRANT_HEADER}: {token}\r\n")
    });
    let content_type = if body.is_empty() {
        ""
    } else {
        "Content-Type: application/json\r\n"
    };
    let raw = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{content_type}{grant_line}\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(raw.as_bytes()).await.expect("sent");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.expect("read");
    String::from_utf8_lossy(&response[9..12])
        .parse()
        .expect("status")
}

#[tokio::test(flavor = "multi_thread")]
async fn signed_seats_gate_gauntlet_and_telemetry_post_routes() {
    const SECRET: &str = "0123456789abcdef-battle-route-auth-secret";
    let seats: Arc<dyn HeroSeats> = Arc::new(SignedBattleSeats::new(Some(SECRET)));
    let (host, _folders) = host_with_seats(Duration::from_secs(3600), TURNS, seats);
    let address = listen(play_router(Arc::new(host))).await;

    let future_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .saturating_add(60_000);
    let display_grant = sign_battle_seat_grant(SECRET, 0, BATTLE_ROLE_DISPLAY, future_ms).unwrap();
    let host_grant = sign_battle_seat_grant(SECRET, 1, BATTLE_ROLE_HOST, future_ms).unwrap();
    let hero_grant = sign_battle_seat_grant(SECRET, 2, "hero", future_ms).unwrap();
    let empty_log = r#"{"entries":[]}"#;

    // Unauthenticated POSTs to all 4 mutating routes MUST return 403 Forbidden.
    assert_eq!(
        request_with_grant(address, "POST", "/battle/gauntlet/aaaaaaaa/next", "", None).await,
        403
    );
    assert_eq!(
        request_with_grant(address, "POST", "/battle/vfx-log/aaaaaaaa", empty_log, None).await,
        403
    );
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/audio-log/aaaaaaaa",
            empty_log,
            None
        )
        .await,
        403
    );
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/finisher-log/aaaaaaaa",
            empty_log,
            None
        )
        .await,
        403
    );

    // `*display` is rejected (403) on gauntlet advance, accepted on all 3 telemetry log routes.
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/gauntlet/aaaaaaaa/next",
            "",
            Some(&display_grant),
        )
        .await,
        403
    );
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/vfx-log/aaaaaaaa",
            empty_log,
            Some(&display_grant),
        )
        .await,
        204
    );
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/audio-log/aaaaaaaa",
            empty_log,
            Some(&display_grant),
        )
        .await,
        204
    );
    // Finisher director is off in this test host, so passing auth reaches 404 (not 403).
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/finisher-log/aaaaaaaa",
            empty_log,
            Some(&display_grant),
        )
        .await,
        404
    );

    // Seated hero grant is rejected (403) on gauntlet advance, accepted on telemetry logs.
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/gauntlet/aaaaaaaa/next",
            "",
            Some(&hero_grant),
        )
        .await,
        403
    );
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/vfx-log/aaaaaaaa",
            empty_log,
            Some(&hero_grant),
        )
        .await,
        204
    );

    // `*host` is accepted on gauntlet advance (reaches 404 since no battle is running, not 403)
    // and on telemetry logs, while still refused (403) on hero hand routes.
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/gauntlet/aaaaaaaa/next",
            "",
            Some(&host_grant),
        )
        .await,
        404
    );
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/vfx-log/aaaaaaaa",
            empty_log,
            Some(&host_grant),
        )
        .await,
        204
    );
    assert_eq!(
        request_with_grant(
            address,
            "GET",
            "/battle/hand/aaaaaaaa?hero=hero",
            "",
            Some(&host_grant),
        )
        .await,
        403
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn signed_seats_gate_omitted_hero_hand_and_read_routes_and_dev_router_sets_sec_headers() {
    const SECRET: &str = "0123456789abcdef-read-routes-secret";
    let seats: Arc<dyn HeroSeats> = Arc::new(SignedBattleSeats::new(Some(SECRET)));
    let (host, _folders) = host_with_seats(Duration::from_secs(3600), TURNS, seats);
    let host = Arc::new(host);
    let address = listen(dev_server_router(Arc::clone(&host))).await;

    let future_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .saturating_add(60_000);
    let display_grant = sign_battle_seat_grant(SECRET, 0, BATTLE_ROLE_DISPLAY, future_ms).unwrap();
    let seat_grant = sign_battle_seat_grant(SECRET, 2, BATTLE_ROLE_SEAT, future_ms).unwrap();

    // Unauthenticated GETs to omitted-hero hand and all battle read routes MUST return 403.
    for path in [
        "/battle/hand/aaaaaaaa",
        "/battle/state/aaaaaaaa",
        "/battle/inspect/aaaaaaaa?col=0&row=0",
        "/battle/timeline/aaaaaaaa",
        "/battle/gauntlet/aaaaaaaa",
        "/battle/finisher/aaaaaaaa",
    ] {
        assert_eq!(
            request_with_grant(address, "GET", path, "", None).await,
            403,
            "unauthenticated GET {path} must fail closed with 403"
        );
    }

    // Non-host read/hand requests MUST NOT lazily spawn an unstarted arena (returns 404).
    for (path, grant) in [
        ("/battle/hand/aaaaaaaa", &seat_grant),
        ("/battle/state/aaaaaaaa", &display_grant),
        ("/battle/inspect/aaaaaaaa?col=0&row=0", &display_grant),
        ("/battle/timeline/aaaaaaaa", &display_grant),
    ] {
        assert_eq!(
            request_with_grant(address, "GET", path, "", Some(grant)).await,
            404,
            "non-host GET {path} must not lazily spawn an unstarted arena"
        );
    }
    assert!(
        host.running(LEVEL).await.is_none(),
        "non-host read/hand routes must leave unstarted level inactive"
    );

    // Once the host starts the battle, valid `*seat` and `*display` grants read it (200).
    host.start(LEVEL, Vec::new()).await.expect("start battle");

    // Valid `*seat` and `*display` grants pass read-route authorization.
    assert_eq!(
        request_with_grant(
            address,
            "GET",
            "/battle/hand/aaaaaaaa",
            "",
            Some(&seat_grant)
        )
        .await,
        200
    );
    assert_eq!(
        request_with_grant(
            address,
            "GET",
            "/battle/state/aaaaaaaa",
            "",
            Some(&display_grant)
        )
        .await,
        200
    );
    assert_eq!(
        request_with_grant(
            address,
            "GET",
            "/battle/inspect/aaaaaaaa?col=0&row=0",
            "",
            Some(&display_grant),
        )
        .await,
        200
    );
    assert_eq!(
        request_with_grant(
            address,
            "GET",
            "/battle/timeline/aaaaaaaa",
            "",
            Some(&display_grant),
        )
        .await,
        200
    );
    assert_eq!(
        request_with_grant(
            address,
            "GET",
            "/battle/finisher/aaaaaaaa",
            "",
            Some(&display_grant),
        )
        .await,
        200
    );
    // No gauntlet started, so passing auth reaches 404 (not 403).
    assert_eq!(
        request_with_grant(
            address,
            "GET",
            "/battle/gauntlet/aaaaaaaa",
            "",
            Some(&display_grant),
        )
        .await,
        404
    );

    // Level-scoped grant minted for level `bbbbbbbb` is rejected (403) on `aaaaaaaa`.
    let other_level_hero = crate::hand::seats::sign_battle_seat_grant_for_level(
        SECRET, 2, "hero", "bbbbbbbb", future_ms,
    )
    .expect("mints bbbbbbbb grant");
    assert_eq!(
        request_with_grant(
            address,
            "GET",
            "/battle/hand/aaaaaaaa?hero=hero",
            "",
            Some(&other_level_hero),
        )
        .await,
        403
    );
    assert_eq!(
        request_with_grant(
            address,
            "GET",
            "/battle/state/aaaaaaaa",
            "",
            Some(&other_level_hero),
        )
        .await,
        403
    );

    // dev_router responses carry security headers (nosniff + CSP).
    let mut stream = TcpStream::connect(address).await.expect("connect");
    let raw = "GET /dev/battle/replays HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    stream.write_all(raw.as_bytes()).await.expect("send");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.expect("read");
    let head = String::from_utf8_lossy(&response).to_ascii_lowercase();
    assert!(
        head.contains("x-content-type-options: nosniff"),
        "dev_router must include nosniff: {head}"
    );
    assert!(
        head.contains("content-security-policy:"),
        "dev_router must include CSP: {head}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn vfx_log_restricts_intro_opening_cancellation_to_display_or_host_and_caps_entries() {
    const SECRET: &str = "0123456789abcdef-vfx-intro-auth-secret";
    const OPENING_TURNS: &str = r#"local turns = {}
function turns.start(encounter)
    for _, spec in ipairs(encounter) do
        local entity = ecs.spawn()
        ecs.set(entity, "Combatant", { id = spec.id, name = spec.name, side = spec.side,
            kind = spec.id, size = "medium" })
        ecs.set(entity, "Position", { col = spec.col, row = spec.row })
        ecs.set(entity, "Health", { hp = 7, max = 7, temp = 0 })
    end
    ecs.set_resource("battle.turn", { round = 1, order = { "hero", "goblin" }, index = 1,
        active = "hero", initiative = { hero = { total = 15 }, goblin = { total = 10 } } })
    ecs.set_resource("battle.state", { phase = "running" })
    host.event("battle_start", { heroes = 1, foes = 1 })
    host.event("initiative", { who = "hero", faces = { 15 }, kept = 15, bonus = 0, total = 15 })
    host.event("initiative", { who = "goblin", faces = { 10 }, kept = 10, bonus = 0, total = 10 })
end
function turns.tick() end
return turns"#;

    let seats: Arc<dyn HeroSeats> = Arc::new(SignedBattleSeats::new(Some(SECRET)));
    let (host, _folders) = host_with_seats(Duration::from_secs(3600), OPENING_TURNS, seats);
    let host = Arc::new(host);
    host.start(LEVEL, Vec::new()).await.expect("start");
    let arena = host.running(LEVEL).await.expect("arena");
    assert!(arena.holds_opening(), "opening hold starts active");
    let number = arena.opening(&[]).expect("opening").number;
    let address = listen(play_router(Arc::clone(&host))).await;

    let future_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .saturating_add(60_000);
    let hero_grant = sign_battle_seat_grant(SECRET, 2, "hero", future_ms).unwrap();
    let seat_grant = sign_battle_seat_grant(SECRET, 3, BATTLE_ROLE_SEAT, future_ms).unwrap();
    let display_grant = sign_battle_seat_grant(SECRET, 0, BATTLE_ROLE_DISPLAY, future_ms).unwrap();

    let intro_skip = serde_json::json!({
        "entries": [{
            "phase": "end",
            "seq": number,
            "recipe": "intro",
            "part": "skip",
            "at_ms": 100.0,
            "duration_ms": 100.0
        }]
    })
    .to_string();

    // Seated hero and `*seat` grants CANNOT send intro reports or cancel TV opening hold.
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/vfx-log/aaaaaaaa",
            &intro_skip,
            Some(&hero_grant),
        )
        .await,
        403
    );
    assert!(arena.holds_opening(), "hero grant must not clear hold");

    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/vfx-log/aaaaaaaa",
            &intro_skip,
            Some(&seat_grant),
        )
        .await,
        403
    );
    assert!(arena.holds_opening(), "*seat grant must not clear hold");

    // `*display` grant CAN report intro end/skip and release the TV opening hold.
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/vfx-log/aaaaaaaa",
            &intro_skip,
            Some(&display_grant),
        )
        .await,
        204
    );
    assert!(!arena.holds_opening(), "*display grant releases hold");

    // Flood with > MOST_LOG_ENTRIES intro entries is bounded and accepted cleanly for display.
    let mut entries = Vec::with_capacity(crate::vfx::MOST_LOG_ENTRIES + 20);
    for seq in 0..(crate::vfx::MOST_LOG_ENTRIES + 20) {
        entries.push(serde_json::json!({
            "phase": "start",
            "seq": seq,
            "recipe": "intro",
            "part": "card",
            "at_ms": 1.0,
            "duration_ms": 1.0
        }));
    }
    let flood = serde_json::json!({ "entries": entries }).to_string();
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/vfx-log/aaaaaaaa",
            &flood,
            Some(&display_grant),
        )
        .await,
        204
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_gauntlet_next_requests_cannot_skip_a_wave() {
    const GAUNTLET_TURNS: &str = r#"local turns = {}
function turns.start(encounter)
    for _, spec in ipairs(encounter) do
        local entity = ecs.spawn()
        ecs.set(entity, "Combatant", { id = spec.id, name = spec.name, side = spec.side,
            kind = spec.id, size = "medium" })
        ecs.set(entity, "Position", { col = spec.col, row = spec.row })
        ecs.set(entity, "Health", { hp = 7, max = 7, temp = 0 })
    end
    ecs.set_resource("battle.turn", { round = 1, order = { "hero", "goblin" }, index = 1,
        active = "hero" })
    local cfg = ecs.get_resource("battle.config") or {}
    if cfg.preset == "gauntlet_w1_ambush" then
        ecs.set_resource("battle.state",
            { phase = "ended", winner = "heroes", reason = "enemies_defeated" })
    else
        ecs.set_resource("battle.state", { phase = "running" })
    end
end
function turns.tick() end
return turns"#;

    let (host, _folders) = host(Duration::from_secs(3600), GAUNTLET_TURNS);
    let address = listen(dev_server_router(Arc::new(host))).await;
    let (start_status, _, _) =
        request(address, "POST", "/dev/battle/gauntlet/aaaaaaaa/start").await;
    assert_eq!(start_status, 200);

    let (s1, s2) = tokio::join!(
        request_with_grant(address, "POST", "/battle/gauntlet/aaaaaaaa/next", "", None),
        request_with_grant(address, "POST", "/battle/gauntlet/aaaaaaaa/next", "", None),
    );
    let mut statuses = [s1, s2];
    statuses.sort_unstable();
    assert_eq!(
        statuses,
        [200, 409],
        "concurrent advance must accept one (200) and reject the second (409)"
    );

    let (status, _, body) = get(address, "/battle/gauntlet/aaaaaaaa").await;
    assert_eq!(status, 200);
    let view: serde_json::Value = serde_json::from_slice(&body).expect("gauntlet json");
    assert_eq!(
        view["wave_number"],
        serde_json::json!(2),
        "gauntlet must advance to wave 2, never skipping to wave 3"
    );
}

#[test]
fn csrf_guard_header_validation_rejects_non_ascii_and_spoofed_forwarded_proto() {
    use axum::http::{HeaderMap, HeaderValue, header};

    let mut spoofed = HeaderMap::new();
    spoofed.insert(header::HOST, HeaderValue::from_static("dungeonflux.com"));
    spoofed.insert(
        header::ORIGIN,
        HeaderValue::from_static("http://dungeonflux.com"),
    );
    spoofed.insert("x-forwarded-proto", HeaderValue::from_static("http, https"));
    assert!(crate::routes::validate_mutating_request_headers(&spoofed).is_err());

    let mut non_ascii_ct = HeaderMap::new();
    non_ascii_ct.insert(header::HOST, HeaderValue::from_static("localhost"));
    non_ascii_ct.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_bytes(b"text/plain\xff").expect("bytes"),
    );
    assert!(crate::routes::validate_mutating_request_headers(&non_ascii_ct).is_err());

    let mut dup_host = HeaderMap::new();
    dup_host.append(header::HOST, HeaderValue::from_static("localhost"));
    dup_host.append(header::HOST, HeaderValue::from_static("evil.example"));
    assert!(crate::routes::validate_mutating_request_headers(&dup_host).is_err());
}

#[test]
fn read_bounded_within_enforces_root_containment_regular_files_and_size_limit() {
    let outer = tempfile::tempdir().expect("outer");
    let root = outer.path().join("root");
    std::fs::create_dir_all(&root).expect("root");
    let inside = root.join("ok.txt");
    std::fs::write(&inside, b"hello").expect("write inside");
    let outside = outer.path().join("secret.txt");
    std::fs::write(&outside, b"top-secret").expect("write outside");

    // File inside root succeeds.
    assert_eq!(
        crate::routes::read_bounded_within(&root, &inside, 64),
        Ok(b"hello".to_vec())
    );
    // Size limit enforced.
    assert_eq!(
        crate::routes::read_bounded_within(&root, &inside, 4),
        Err(crate::routes::SendError::TooLarge)
    );
    // Directory is rejected.
    assert_eq!(
        crate::routes::read_bounded_within(&root, &root, 64),
        Err(crate::routes::SendError::Missing)
    );
    // Escape via `..` outside root is rejected.
    assert_eq!(
        crate::routes::read_bounded_within(&root, &root.join("../secret.txt"), 64),
        Err(crate::routes::SendError::Missing)
    );
    // Symlink pointing outside root is rejected when the OS allows creating symlinks.
    let link = root.join("escape.txt");
    #[cfg(unix)]
    let link_created = std::os::unix::fs::symlink(&outside, &link).is_ok();
    #[cfg(windows)]
    let link_created = std::os::windows::fs::symlink_file(&outside, &link).is_ok();
    if link_created {
        assert_eq!(
            crate::routes::read_bounded_within(&root, &link, 64),
            Err(crate::routes::SendError::Missing)
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn level_a_grant_is_rejected_on_level_b_hand_vfx_audio_finisher_and_opening_hold() {
    const SECRET: &str = "0123456789abcdef-level-scope-regression-secret";
    const OPENING_TURNS: &str = r#"local turns = {}
function turns.start(encounter)
    for _, spec in ipairs(encounter) do
        local entity = ecs.spawn()
        ecs.set(entity, "Combatant", { id = spec.id, name = spec.name, side = spec.side,
            kind = spec.id, size = "medium" })
        ecs.set(entity, "Position", { col = spec.col, row = spec.row })
        ecs.set(entity, "Health", { hp = 7, max = 7, temp = 0 })
    end
    ecs.set_resource("battle.turn", { round = 1, order = { "hero", "goblin" }, index = 1,
        active = "hero", initiative = { hero = { total = 15 }, goblin = { total = 10 } } })
    ecs.set_resource("battle.state", { phase = "running" })
    host.event("battle_start", { heroes = 1, foes = 1 })
    host.event("initiative", { who = "hero", faces = { 15 }, kept = 15, bonus = 0, total = 15 })
    host.event("initiative", { who = "goblin", faces = { 10 }, kept = 10, bonus = 0, total = 10 })
end
function turns.tick() end
return turns"#;

    let seats: Arc<dyn HeroSeats> = Arc::new(SignedBattleSeats::new(Some(SECRET)));
    let (host, _folders) = host_with_seats(Duration::from_secs(3600), OPENING_TURNS, seats);
    let host = Arc::new(host);
    host.start(LEVEL, Vec::new()).await.expect("start level_b");
    let arena = host.running(LEVEL).await.expect("arena");
    assert!(arena.holds_opening(), "opening hold starts active");
    let number = arena.opening(&[]).expect("opening").number;
    let address = listen(play_router(Arc::clone(&host))).await;

    let future_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .saturating_add(60_000);
    // Grants minted specifically for `level_a` must NEVER work on `LEVEL` (`aaaaaaaa`).
    let level_a_display = crate::hand::seats::sign_battle_seat_grant_for_level(
        SECRET,
        0,
        BATTLE_ROLE_DISPLAY,
        "level_a",
        future_ms,
    )
    .expect("mints level_a display grant");
    let level_a_host = crate::hand::seats::sign_battle_seat_grant_for_level(
        SECRET,
        1,
        BATTLE_ROLE_HOST,
        "level_a",
        future_ms,
    )
    .expect("mints level_a host grant");
    let empty_log = r#"{"entries":[]}"#;
    let intro_skip = serde_json::json!({
        "entries": [{
            "phase": "end",
            "seq": number,
            "recipe": "intro",
            "part": "skip",
            "at_ms": 100.0,
            "duration_ms": 100.0
        }]
    })
    .to_string();

    for grant in [&level_a_display, &level_a_host] {
        assert_eq!(
            request_with_grant(address, "GET", "/battle/hand/aaaaaaaa", "", Some(grant)).await,
            403
        );
        assert_eq!(
            request_with_grant(
                address,
                "POST",
                "/battle/vfx-log/aaaaaaaa",
                empty_log,
                Some(grant)
            )
            .await,
            403
        );
        assert_eq!(
            request_with_grant(
                address,
                "POST",
                "/battle/vfx-log/aaaaaaaa",
                &intro_skip,
                Some(grant)
            )
            .await,
            403
        );
        assert_eq!(
            request_with_grant(
                address,
                "POST",
                "/battle/audio-log/aaaaaaaa",
                empty_log,
                Some(grant)
            )
            .await,
            403
        );
        assert_eq!(
            request_with_grant(address, "GET", "/battle/finisher/aaaaaaaa", "", Some(grant)).await,
            403
        );
        assert_eq!(
            request_with_grant(
                address,
                "POST",
                "/battle/finisher-log/aaaaaaaa",
                empty_log,
                Some(grant)
            )
            .await,
            403
        );
    }
    assert!(
        arena.holds_opening(),
        "level_a display/host grant must not release opening hold on aaaaaaaa"
    );

    // A grant scoped to `aaaaaaaa` succeeds on all of them (finisher-log returns 404 when
    // finisher director is off, proving auth passed).
    let level_b_display = crate::hand::seats::sign_battle_seat_grant_for_level(
        SECRET,
        0,
        BATTLE_ROLE_DISPLAY,
        LEVEL,
        future_ms,
    )
    .expect("mints aaaaaaaa display grant");
    assert_eq!(
        request_with_grant(
            address,
            "GET",
            "/battle/hand/aaaaaaaa",
            "",
            Some(&level_b_display)
        )
        .await,
        200
    );
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/audio-log/aaaaaaaa",
            empty_log,
            Some(&level_b_display)
        )
        .await,
        204
    );
    assert_eq!(
        request_with_grant(
            address,
            "GET",
            "/battle/finisher/aaaaaaaa",
            "",
            Some(&level_b_display)
        )
        .await,
        200
    );
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/finisher-log/aaaaaaaa",
            empty_log,
            Some(&level_b_display)
        )
        .await,
        404
    );
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/vfx-log/aaaaaaaa",
            &intro_skip,
            Some(&level_b_display)
        )
        .await,
        204
    );
    assert!(
        !arena.holds_opening(),
        "matching level display grant releases opening hold"
    );
}

#[test]
fn battle_csp_defaults_to_wss_only_and_forbids_cleartext_ws_in_https_or_production() {
    use axum::http::{HeaderMap, HeaderValue, header};

    fn connect_src(csp: &str) -> &str {
        csp.split(';')
            .map(str::trim)
            .find(|directive| directive.starts_with("connect-src "))
            .expect("connect-src directive present")
    }
    assert_eq!(
        connect_src(crate::routes::BATTLE_CSP),
        "connect-src 'self' wss:"
    );
    assert_eq!(
        connect_src(crate::routes::BATTLE_CSP_LOCAL_HTTP),
        "connect-src 'self' ws: wss:"
    );

    // Missing Host or public Host fails closed to wss:-only BATTLE_CSP.
    assert_eq!(
        crate::routes::battle_csp_for_request(&HeaderMap::new(), false),
        crate::routes::BATTLE_CSP
    );
    let mut public_host = HeaderMap::new();
    public_host.insert(
        header::HOST,
        HeaderValue::from_static("play.dungeonflux.com"),
    );
    assert_eq!(
        crate::routes::battle_csp_for_request(&public_host, false),
        crate::routes::BATTLE_CSP
    );

    // Loopback HTTP in non-production allows local ws:; production or X-Forwarded-Proto: https
    // forbids ws:.
    let mut local = HeaderMap::new();
    local.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7892"));
    assert_eq!(
        crate::routes::battle_csp_for_request(&local, false),
        crate::routes::BATTLE_CSP_LOCAL_HTTP
    );
    assert_eq!(
        crate::routes::battle_csp_for_request(&local, true),
        crate::routes::BATTLE_CSP
    );
    local.insert("x-forwarded-proto", HeaderValue::from_static("http, https"));
    assert_eq!(
        crate::routes::battle_csp_for_request(&local, false),
        crate::routes::BATTLE_CSP
    );
}

#[tokio::test]
async fn battle_view_cache_reuses_arc_at_same_revision_and_invalidates_on_step() {
    let (host, _folders) = host(Duration::from_secs(3600), TURNS);
    let host = Arc::new(host);

    let first = host
        .watch_battle_json("aaaaaaaa", 1, true)
        .await
        .expect("initial battle view JSON");
    let second = host
        .watch_battle_json("aaaaaaaa", 2, true)
        .await
        .expect("cached battle view JSON");
    assert!(
        Arc::ptr_eq(&first, &second),
        "concurrent/repeated watchers at the same battle revision must share one Arc<Vec<u8>>"
    );

    // Pausing bumps the arena revision and invalidates the cached BattleView.
    let arena = host.running("aaaaaaaa").await.expect("arena running");
    arena.set_paused(Some(true));
    let third = host
        .watch_battle_json("aaaaaaaa", 3, true)
        .await
        .expect("post-pause battle view JSON");
    assert!(
        !Arc::ptr_eq(&first, &third),
        "arena revision bump must rebuild and replace cached BattleView"
    );
    let parsed: serde_json::Value = serde_json::from_slice(&third).expect("valid json");
    assert_eq!(parsed["paused"], serde_json::json!(true));
}

async fn post_json(
    address: std::net::SocketAddr,
    path: &str,
    body: &str,
) -> (u16, String, Vec<u8>) {
    let mut stream = TcpStream::connect(address).await.expect("connected");
    let raw = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(raw.as_bytes()).await.expect("sent");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.expect("read");
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("a header end");
    let head = String::from_utf8_lossy(&response[..split]).to_string();
    let status = head[9..12].parse().expect("a status");
    let content_type = head
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-type: ")
                .map(str::to_owned)
        })
        .unwrap_or_default();
    (status, content_type, response[split + 4..].to_vec())
}

#[tokio::test(flavor = "multi_thread")]
async fn dev_reset_applies_hero_states_and_hero_states_endpoint_exposes_them() {
    use crate::routes::BattleHeroStatesView;
    use df_battle_script::HeroBattleState;
    use std::collections::BTreeMap;

    let (address, _folders) = serve(Duration::from_secs(3600)).await;
    let mut spell_slots = BTreeMap::new();
    spell_slots.insert(1, 2);
    spell_slots.insert(2, 1);
    let mut ammunition = BTreeMap::new();
    ammunition.insert("arrow".to_owned(), 11);
    let mut materials = BTreeMap::new();
    materials.insert("diamonds".to_owned(), 300);

    let injected = HeroBattleState {
        hero_id: "hero".to_owned(),
        hp: 4,
        max_hp: 7,
        temp_hp: 3,
        spell_slots: spell_slots.clone(),
        pact_slots_left: None,
        ammunition: ammunition.clone(),
        exhaustion: 2,
        concentration: Some("bless".to_owned()),
        material_components: Some(materials.clone()),
    };

    let body = serde_json::json!({ "hero_states": [injected] }).to_string();
    let (status, _, reply_bytes) =
        post_json(address, "/dev/battle/reset?level=aaaaaaaa", &body).await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&reply_bytes));
    let reply: DevReply = serde_json::from_slice(&reply_bytes).expect("dev reply");
    assert!(reply.errors.is_empty(), "{:?}", reply.errors);

    // Both /dev/battle/hero-states/{level} and /battle/hero-states/{level} report synced resources.
    for path in [
        "/dev/battle/hero-states/aaaaaaaa",
        "/battle/hero-states/aaaaaaaa",
    ] {
        let (status, _, bytes) = get(address, path).await;
        assert_eq!(status, 200, "{path}: {}", String::from_utf8_lossy(&bytes));
        let view: BattleHeroStatesView = serde_json::from_slice(&bytes).expect("hero states view");
        assert_eq!(view.level, "aaaaaaaa");
        let hero = view
            .hero_states
            .iter()
            .find(|h| h.hero_id == "hero")
            .expect("hero present");
        assert_eq!(hero.hp, 4);
        assert_eq!(hero.max_hp, 7);
        assert_eq!(hero.temp_hp, 3);
        assert_eq!(hero.spell_slots, spell_slots);
        assert_eq!(hero.ammunition, ammunition);
        assert_eq!(hero.exhaustion, 2);
        assert_eq!(hero.concentration.as_deref(), Some("bless"));
        assert_eq!(hero.material_components, Some(materials.clone()));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn gauntlet_advance_carries_hero_states_and_applies_short_rest_only_when_configured() {
    use crate::routes::BattleHeroStatesView;
    use df_battle_script::HeroBattleState;
    use std::collections::BTreeMap;

    // Minimal scripted arena where heroes spawn at full 40/40 HP and 3/2 spell slots on each wave,
    // proving wave transitions preserve damaged HP / spent slots / ammo / exhaustion rather than
    // granting a free Long Rest.
    let turns = r#"local turns = {}
function turns.start(encounter)
    local order = {}
    for _, spec in ipairs(encounter) do
        local entity = ecs.spawn()
        ecs.set(entity, "Combatant", {
            id = spec.id, name = spec.name, side = spec.side,
            kind = spec.id, size = "medium",
        })
        ecs.set(entity, "Position", { col = spec.col, row = spec.row })
        ecs.set(entity, "Health", { hp = 40, max = 40, temp = 0 })
        ecs.set(entity, "Resources", { slots = { 3, 2 }, ammunition = { arrow = 20 } })
        ecs.set(entity, "Conditions", {})
        order[#order + 1] = spec.id
    end
    ecs.set_resource("battle.turn", { round = 1, order = order, index = 1, active = "hero" })
    ecs.set_resource("battle.state", { phase = "running" })
end
function turns.tick() end
return turns"#;

    let (host, _folders) = host(Duration::from_secs(3600), turns);
    let host = Arc::new(host);
    let address = listen(dev_server_router(Arc::clone(&host))).await;

    // Start gauntlet Wave 1 (short_rest_after = false).
    let (status, _, _) = request(address, "POST", "/dev/battle/gauntlet/aaaaaaaa/start").await;
    assert_eq!(status, 200);

    // Simulate Wave 1 combat attrition: 16/40 HP, 1 level-1 slot left, 0 level-2 slots left,
    // 9 arrows left, Exhaustion 1, concentrating on "bless".
    let arena_w1 = host.running("aaaaaaaa").await.expect("wave 1 arena");
    let mut slots = BTreeMap::new();
    slots.insert(1, 1);
    slots.insert(2, 0);
    let mut ammo = BTreeMap::new();
    ammo.insert("arrow".to_owned(), 9);
    arena_w1
        .sync_hero_states(vec![HeroBattleState {
            hero_id: "hero".to_owned(),
            hp: 16,
            max_hp: 40,
            temp_hp: 0,
            spell_slots: slots.clone(),
            pact_slots_left: None,
            ammunition: ammo.clone(),
            exhaustion: 1,
            concentration: Some("bless".to_owned()),
            material_components: Some(BTreeMap::new()),
        }])
        .await
        .expect("sync wave 1 attrition");

    // Advance Wave 1 -> Wave 2 (Wave 1 has short_rest_after = false: NO recovery at all).
    let (status, _, bytes) = request(address, "POST", "/dev/battle/gauntlet/aaaaaaaa/next").await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&bytes));
    let w2_view: BattleHeroStatesView = {
        let (st, _, b) = get(address, "/dev/battle/hero-states/aaaaaaaa").await;
        assert_eq!(st, 200);
        serde_json::from_slice(&b).expect("w2 hero states")
    };
    let w2_hero = w2_view
        .hero_states
        .iter()
        .find(|h| h.hero_id == "hero")
        .expect("w2 hero");
    assert_eq!(
        w2_hero.hp, 16,
        "Wave 1 -> Wave 2 (no short rest) must keep exact HP"
    );
    assert_eq!(
        w2_hero.spell_slots, slots,
        "spent spell slots carry into Wave 2"
    );
    assert_eq!(
        w2_hero.ammunition, ammo,
        "expended arrows carry into Wave 2"
    );
    assert_eq!(w2_hero.exhaustion, 1, "Exhaustion carries into Wave 2");
    assert_eq!(
        w2_hero.concentration.as_deref(),
        Some("bless"),
        "Concentration carries across back-to-back waves without a rest"
    );

    // Advance Wave 2 -> Wave 3 (Wave 2 has short_rest_after = true: Short Rest partial HP heal,
    // Concentration ends, but regular spell slots, ammo, and Exhaustion stay expended!).
    let (status, _, bytes) = request(address, "POST", "/dev/battle/gauntlet/aaaaaaaa/next").await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&bytes));
    let w3_view: BattleHeroStatesView = {
        let (st, _, b) = get(address, "/dev/battle/hero-states/aaaaaaaa").await;
        assert_eq!(st, 200);
        serde_json::from_slice(&b).expect("w3 hero states")
    };
    let w3_hero = w3_view
        .hero_states
        .iter()
        .find(|h| h.hero_id == "hero")
        .expect("w3 hero");
    assert_eq!(
        w3_hero.hp, 26,
        "Wave 2 -> Wave 3 Short Rest heals 25% of 40 max HP (16 + 10 = 26, NOT full 40 Long Rest)"
    );
    assert_eq!(
        w3_hero.spell_slots, slots,
        "Short Rest must NOT restore regular spell slots"
    );
    assert_eq!(
        w3_hero.ammunition, ammo,
        "Short Rest must NOT refill arrows"
    );
    assert_eq!(
        w3_hero.exhaustion, 1,
        "Short Rest must NOT clear Exhaustion"
    );
    assert_eq!(
        w3_hero.concentration, None,
        "1-hour Short Rest ends Concentration"
    );
}

async fn request_with_grant_body(
    address: std::net::SocketAddr,
    method: &str,
    path: &str,
    body: &str,
    grant: Option<&str>,
) -> (u16, Vec<u8>) {
    let mut stream = TcpStream::connect(address).await.expect("connected");
    let grant_line = grant.map_or_else(String::new, |token| {
        format!("{BATTLE_SEAT_GRANT_HEADER}: {token}\r\n")
    });
    let content_type = if body.is_empty() {
        ""
    } else {
        "Content-Type: application/json\r\n"
    };
    let raw = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{content_type}{grant_line}\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(raw.as_bytes()).await.expect("sent");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.expect("read");
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("a header end");
    let status = String::from_utf8_lossy(&response[9..12])
        .parse()
        .expect("status");
    (status, response[split + 4..].to_vec())
}

#[tokio::test(flavor = "multi_thread")]
async fn host_launch_on_play_router_requires_matching_host_grant_and_applies_preset_and_party() {
    const SECRET: &str = "0123456789abcdef-host-launch-route-secret";
    let turns = r#"local turns = {}
function turns.start(encounter)
    local cfg = ecs.get_resource("battle.config") or {}
    local party = ecs.get_resource("battle.party") or {}
    local hero_name = (party[1] and party[1].name) or "DefaultHero"
    local foe_name = cfg.preset or "default_preset"
    local hero = ecs.spawn()
    ecs.set(hero, "Combatant", {
        id = "hero", name = hero_name, side = "heroes", kind = "hero", size = "medium",
    })
    ecs.set(hero, "Position", { col = 0, row = 0 })
    ecs.set(hero, "Health", { hp = 20, max = 20, temp = 0 })
    local foe = ecs.spawn()
    ecs.set(foe, "Combatant", {
        id = "foe", name = foe_name, side = "enemies", kind = "goblin", size = "medium",
    })
    ecs.set(foe, "Position", { col = 5, row = 0 })
    ecs.set(foe, "Health", { hp = 12, max = 12, temp = 0 })
    ecs.set_resource("battle.turn", {
        round = 1, order = { "hero", "foe" }, index = 1, active = "hero",
    })
    ecs.set_resource("battle.state", { phase = "running" })
end
function turns.tick() end
return turns"#;

    let seats: Arc<dyn HeroSeats> = Arc::new(SignedBattleSeats::new(Some(SECRET)));
    let (host, _folders) = host_with_seats(Duration::from_secs(3600), turns, seats);
    let host = Arc::new(host);
    let address = listen(play_router(Arc::clone(&host))).await;

    let future_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .saturating_add(60_000);
    let display_grant = sign_battle_seat_grant(SECRET, 0, BATTLE_ROLE_DISPLAY, future_ms).unwrap();
    let hero_grant = sign_battle_seat_grant(SECRET, 2, "hero", future_ms).unwrap();
    let other_level_host_grant = crate::hand::seats::sign_battle_seat_grant_for_level(
        SECRET,
        1,
        BATTLE_ROLE_HOST,
        "bbbbbbbb",
        future_ms,
    )
    .unwrap();
    let host_grant = crate::hand::seats::sign_battle_seat_grant_for_level(
        SECRET,
        1,
        BATTLE_ROLE_HOST,
        LEVEL,
        future_ms,
    )
    .unwrap();

    let payload = serde_json::json!({
        "preset": "wolves",
        "party": [{ "id": "hero", "name": "Ser Veyra", "class": "paladin", "level": 5 }],
    })
    .to_string();

    // Missing grant, `*display`, hero seat grant, and wrong-level `*host` grant MUST return 403.
    for (label, grant) in [
        ("none", None),
        ("display", Some(display_grant.as_str())),
        ("hero", Some(hero_grant.as_str())),
        ("other-level host", Some(other_level_host_grant.as_str())),
    ] {
        assert_eq!(
            request_with_grant(address, "POST", "/battle/launch/aaaaaaaa", &payload, grant).await,
            403,
            "POST /battle/launch/aaaaaaaa with {label} grant must return 403"
        );
    }
    assert!(
        host.running(LEVEL).await.is_none(),
        "rejected launch requests must not start the arena"
    );

    // Valid matching `*host` grant succeeds (200) and starts the level with custom preset & party.
    let (status, body) = request_with_grant_body(
        address,
        "POST",
        "/battle/launch/aaaaaaaa",
        &payload,
        Some(&host_grant),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let reply: DevReply = serde_json::from_slice(&body).expect("dev reply");
    assert_eq!(reply.levels, vec![LEVEL.to_owned()]);
    assert!(reply.errors.is_empty(), "{:?}", reply.errors);

    let (state_status, state_body) = request_with_grant_body(
        address,
        "GET",
        "/battle/state/aaaaaaaa",
        "",
        Some(&display_grant),
    )
    .await;
    assert_eq!(
        state_status,
        200,
        "{}",
        String::from_utf8_lossy(&state_body)
    );
    let view: BattleView = serde_json::from_slice(&state_body).expect("battle view");
    assert_eq!(
        view.combatants
            .iter()
            .find(|c| c.id == "hero")
            .map(|c| c.name.as_str()),
        Some("Ser Veyra")
    );
    assert_eq!(
        view.combatants
            .iter()
            .find(|c| c.id == "foe")
            .map(|c| c.name.as_str()),
        Some("wolves")
    );
    let arena = host.running(LEVEL).await.expect("arena started");
    assert_eq!(arena.party().len(), 1);
    assert_eq!(arena.party()[0]["name"], serde_json::json!("Ser Veyra"));

    // Empty body POST with valid `*host` grant resets the arena cleanly keeping the host's party.
    let (empty_status, empty_body) = request_with_grant_body(
        address,
        "POST",
        "/battle/launch/aaaaaaaa",
        "",
        Some(&host_grant),
    )
    .await;
    assert_eq!(
        empty_status,
        200,
        "{}",
        String::from_utf8_lossy(&empty_body)
    );
    let empty_reply: DevReply = serde_json::from_slice(&empty_body).expect("dev reply");
    assert!(empty_reply.errors.is_empty(), "{:?}", empty_reply.errors);
    let reset_arena = host.running(LEVEL).await.expect("arena reset");
    assert_ne!(reset_arena.id(), arena.id(), "launch starts a fresh arena");
    assert_ne!(
        reset_arena.seed(),
        arena.seed(),
        "player launches reused a seed"
    );
    assert_eq!(reset_arena.party().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn host_launch_pre_claims_heroes_before_opening_ends_and_waits_for_phone_input() {
    use df_battle_hand::wire::HandView;

    const SECRET: &str = "0123456789abcdef-preclaim-launch-secret";
    const PRECLAIM_TURNS: &str = r#"local turns = {}
local function entity_of(id)
    for _, entity in ipairs(ecs.query({ "Combatant" })) do
        if ecs.get(entity, "Combatant").id == id then return entity end
    end
end
function turns.start()
    local specs = { { "hero", "Hero", "heroes", 0 }, { "goblin", "Goblin", "enemies", 4 } }
    for _, spec in ipairs(specs) do
        local entity = ecs.spawn()
        ecs.set(entity, "Combatant", { id = spec[1], name = spec[2], side = spec[3],
            kind = "fighter", level = 3, size = "medium", player = spec[3] == "heroes" })
        ecs.set(entity, "Position", { col = spec[4], row = 0 })
        ecs.set(entity, "Health", { hp = 9, max = 9, temp = 0 })
        ecs.set(entity, "Stats", { ac = 16, speed = 30 })
        ecs.set(entity, "Derived", { ac = 16, bloodied = false })
        ecs.set(entity, "Resources",
            { action = 1, bonus_action = 1, reaction = 1, movement_ft = 30 })
    end
    ecs.set_resource("battle.turn", {
        round = 1, order = { "hero", "goblin" }, index = 1, active = "hero", acting = "hero",
        initiative = { hero = { total = 17 }, goblin = { total = 8 } },
    })
    ecs.set_resource("battle.state", { phase = "running" })
    host.event("battle_start", { heroes = 1, foes = 1 })
    host.event("initiative", { who = "hero", faces = { 17 }, kept = 17, bonus = 0, total = 17 })
    host.event("initiative", { who = "goblin", faces = { 8 }, kept = 8, bonus = 0, total = 8 })
end
function turns.tick()
    local hand = require("hand")
    local turn = ecs.get_resource("battle.turn")
    local id = turn.active
    local at = ecs.get(entity_of(id), "Position")
    local legal = id == "hero" and {
        { kind = "move", col = at.col + 1, row = 0, cost = 5,
            path = { { col = at.col + 1, row = 0 } } },
        { kind = "end_turn" },
    } or { { kind = "end_turn" } }
    if hand.hold(id, legal) then return "waiting" end
    local action = hand.take(id, legal)
    if not action then
        action = id == "hero" and legal[1] or { kind = "end_turn" }
    end
    if action.kind == "move" then
        ecs.set(entity_of(id), "Position", { col = action.col, row = action.row })
        host.event("move",
            { who = id, from = at, to = { col = action.col, row = action.row }, cost_ft = 5 })
    else
        turn.active = id == "hero" and "goblin" or "hero"
        turn.acting = turn.active
        ecs.set_resource("battle.turn", turn)
    end
    return "running"
end
return turns"#;

    let levels = catalog_directory();
    let package = tempfile::tempdir().expect("temporary folder");
    write(package.path(), "index.html", "<!doctype html>page");
    let assets = tempfile::tempdir().expect("temporary folder");
    write(assets.path(), "scripts/encounter.lua", ENCOUNTER);
    write(assets.path(), "scripts/hand.lua", crate::hand_tests::HAND);
    write(assets.path(), "scripts/turns.lua", PRECLAIM_TURNS);
    let catalog = LevelCatalog::load(levels.path()).expect("a catalog");
    let settings = BattleSettings {
        assets_directory: assets.path().to_owned(),
        seed: 1,
        tick: Duration::from_millis(15),
        preset: None,
        party: None,
        replays_directory: package.path().join("replays"),
    };
    let seats: Arc<dyn HeroSeats> = Arc::new(SignedBattleSeats::new(Some(SECRET)));
    let host = Arc::new(BattleHost::new(
        catalog,
        settings,
        package.path().to_owned(),
        Vec::new(),
        seats,
    ));
    let address = listen(play_router(Arc::clone(&host))).await;

    let future_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .saturating_add(60_000);
    let host_grant = crate::hand::seats::sign_battle_seat_grant_for_level(
        SECRET,
        1,
        BATTLE_ROLE_HOST,
        LEVEL,
        future_ms,
    )
    .unwrap();
    let display_grant = crate::hand::seats::sign_battle_seat_grant_for_level(
        SECRET,
        0,
        BATTLE_ROLE_DISPLAY,
        LEVEL,
        future_ms,
    )
    .unwrap();
    let hero_grant =
        crate::hand::seats::sign_battle_seat_grant_for_level(SECRET, 2, "hero", LEVEL, future_ms)
            .unwrap();

    // Launch with pre-claimed heroes (including an enemy + nonexistent id which must be ignored).
    let payload = serde_json::json!({
        "claimed_heroes": ["hero", "goblin", "nonexistent"],
    })
    .to_string();
    let (status, body) = request_with_grant_body(
        address,
        "POST",
        "/battle/launch/aaaaaaaa",
        &payload,
        Some(&host_grant),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let reply: DevReply = serde_json::from_slice(&body).expect("dev reply");
    assert!(reply.errors.is_empty(), "{:?}", reply.errors);

    let arena = host.running(LEVEL).await.expect("arena started");
    assert_eq!(
        arena.initial_claimed_count(),
        1,
        "only valid spawned player heroes are pre-claimed"
    );
    assert!(
        arena.holds_opening(),
        "opening hold remains active after atomic pre-claim"
    );

    // Even during the opening, the phone sees its hero is already claimed (`controlled == true`).
    let (hand_status, hand_bytes) = request_with_grant_body(
        address,
        "GET",
        "/battle/hand/aaaaaaaa?hero=hero",
        "",
        Some(&hero_grant),
    )
    .await;
    assert_eq!(hand_status, 200);
    let opening_hand: HandView = serde_json::from_slice(&hand_bytes).expect("hand view");
    assert!(opening_hand.opening);
    let opening_sheet = opening_hand.sheet.expect("hero sheet");
    assert!(opening_sheet.controlled, "hero is pre-claimed on launch");
    assert!(
        opening_sheet.offer.is_none(),
        "offer stays hidden while opening plays"
    );

    // Release the opening hold: paced ticks must wait for phone input instead of auto-moving.
    let opening_number = arena.opening(&[]).expect("opening").number;
    let intro_skip = serde_json::json!({
        "entries": [{
            "phase": "end",
            "seq": opening_number,
            "recipe": "intro",
            "part": "skip",
            "at_ms": 100.0,
            "duration_ms": 100.0
        }]
    })
    .to_string();
    assert_eq!(
        request_with_grant(
            address,
            "POST",
            "/battle/vfx-log/aaaaaaaa",
            &intro_skip,
            Some(&display_grant),
        )
        .await,
        204
    );

    // Wait for the first post-opening tick to publish the phone's offer, then wait extra ticks
    // to prove the hero NEVER auto-plays.
    let mut waited_view = None;
    for _ in 0..80 {
        let (st, bytes) = request_with_grant_body(
            address,
            "GET",
            "/battle/state/aaaaaaaa",
            "",
            Some(&display_grant),
        )
        .await;
        assert_eq!(st, 200);
        let view: BattleView = serde_json::from_slice(&bytes).expect("battle view");
        if view.waiting_on.as_deref() == Some("hero") {
            waited_view = Some(view);
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let view = waited_view.expect("battle must pause and wait for pre-claimed hero");
    assert_eq!(hero_col(&view), 0, "pre-claimed hero must not auto-move");

    tokio::time::sleep(Duration::from_millis(90)).await;
    let (_, after_bytes) = request_with_grant_body(
        address,
        "GET",
        "/battle/state/aaaaaaaa",
        "",
        Some(&display_grant),
    )
    .await;
    let after_view: BattleView = serde_json::from_slice(&after_bytes).expect("battle view");
    assert_eq!(
        after_view.waiting_on.as_deref(),
        Some("hero"),
        "battle must stay waiting on pre-claimed hero across paced ticks"
    );
    assert_eq!(
        hero_col(&after_view),
        0,
        "pre-claimed hero must still be at starting square after multiple ticks"
    );

    let (_, hand_bytes) = request_with_grant_body(
        address,
        "GET",
        "/battle/hand/aaaaaaaa?hero=hero",
        "",
        Some(&hero_grant),
    )
    .await;
    let hand_view: HandView = serde_json::from_slice(&hand_bytes).expect("hand view");
    let sheet = hand_view.sheet.expect("hero sheet");
    assert!(sheet.controlled);
    assert!(
        sheet.offer.is_some(),
        "pre-claimed hero phone receives turn offer without manual claim"
    );
}

async fn post_raw_with_grant(
    address: std::net::SocketAddr,
    path: &str,
    body: &[u8],
    content_type: &str,
    grant: Option<&str>,
) -> (u16, Vec<u8>) {
    let mut stream = TcpStream::connect(address).await.expect("connected");
    let grant_line = grant.map_or_else(String::new, |token| {
        format!("{BATTLE_SEAT_GRANT_HEADER}: {token}\r\n")
    });
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: {content_type}\r\n\
         {grant_line}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.expect("head sent");
    stream.write_all(body).await.expect("body sent");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.expect("read");
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("a header end");
    let status = String::from_utf8_lossy(&response[9..12])
        .parse()
        .expect("status");
    (status, response[split + 4..].to_vec())
}

fn synthetic_turnaround_png() -> Vec<u8> {
    let mut img = image::RgbaImage::from_pixel(300, 200, image::Rgba([238, 232, 222, 255]));
    // Draw a clear adventurer figure inside the left-third turnaround panel (x: 28..72, y: 30..185)
    for y in 30..185 {
        for x in 28..72 {
            img.put_pixel(x, y, image::Rgba([38, 92, 134, 255]));
        }
    }
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("encode synthetic png");
    out.into_inner()
}

#[tokio::test(flavor = "multi_thread")]
async fn studio_backdrop_keyer_produces_transparent_256x384_standee_and_serves_via_route() {
    use crate::standee::{STANDEE_HEIGHT_PX, STANDEE_WIDTH_PX};

    const SECRET: &str = "0123456789abcdef-standee-route-secret";
    let seats: Arc<dyn HeroSeats> = Arc::new(SignedBattleSeats::new(Some(SECRET)));
    let (host, _folders) = host_with_seats(Duration::from_secs(3600), TURNS, seats);
    let host = Arc::new(host);
    let address = listen(play_router(Arc::clone(&host))).await;

    let future_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .saturating_add(60_000);
    let host_grant = crate::hand::seats::sign_battle_seat_grant_for_level(
        SECRET,
        1,
        BATTLE_ROLE_HOST,
        LEVEL,
        future_ms,
    )
    .unwrap();
    let raw_png = synthetic_turnaround_png();

    // Unauthenticated upload must be rejected (403).
    let (unauth_status, _) = post_raw_with_grant(
        address,
        "/battle/standee/aaaaaaaa/hero-3?mode=turnaround_front",
        &raw_png,
        "application/octet-stream",
        None,
    )
    .await;
    assert_eq!(unauth_status, 403);

    // Host-authorized upload keys out the studio backdrop and stores a 256x384 RGBA PNG.
    let (upload_status, upload_body) = post_raw_with_grant(
        address,
        "/battle/standee/aaaaaaaa/hero-3?mode=turnaround_front",
        &raw_png,
        "application/octet-stream",
        Some(&host_grant),
    )
    .await;
    assert_eq!(
        upload_status,
        200,
        "{}",
        String::from_utf8_lossy(&upload_body)
    );
    let upload_json: serde_json::Value = serde_json::from_slice(&upload_body).expect("upload json");
    assert_eq!(
        upload_json["standee_url"],
        "/battle/standee/aaaaaaaa/hero-3.png"
    );

    let (get_status, content_type, png_bytes) =
        get(address, "/battle/standee/aaaaaaaa/hero-3.png").await;
    assert_eq!(get_status, 200);
    assert_eq!(content_type, "image/png");
    let decoded = image::load_from_memory(&png_bytes)
        .expect("valid png")
        .to_rgba8();
    assert_eq!(decoded.dimensions(), (STANDEE_WIDTH_PX, STANDEE_HEIGHT_PX));
    assert_eq!(
        decoded.get_pixel(0, 0).0[3],
        0,
        "studio backdrop corners must be transparent"
    );
    assert_eq!(
        decoded
            .get_pixel(STANDEE_WIDTH_PX / 2, STANDEE_HEIGHT_PX - 30)
            .0[3],
        255,
        "centered foreground figure must remain opaque"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn dynamic_encounter_spawns_named_srd_monsters_allies_and_attaches_visuals() {
    use df_battle_hand::wire::HandView;

    const SECRET: &str = "0123456789abcdef-dynamic-encounter-secret";
    let real_assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/battle")
        .canonicalize()
        .expect("real assets/battle directory");
    let levels = catalog_directory();
    let package = tempfile::tempdir().expect("temporary folder");
    write(package.path(), "index.html", "<!doctype html>page");
    let catalog = LevelCatalog::load(levels.path()).expect("a catalog");
    let settings = BattleSettings {
        assets_directory: real_assets,
        seed: 7,
        tick: Duration::from_secs(3600),
        preset: None,
        party: None,
        replays_directory: package.path().join("replays"),
    };
    let seats: Arc<dyn HeroSeats> = Arc::new(SignedBattleSeats::new(Some(SECRET)));
    let host = Arc::new(BattleHost::new(
        catalog,
        settings,
        package.path().to_owned(),
        Vec::new(),
        seats,
    ));
    let address = listen(play_router(Arc::clone(&host))).await;

    let future_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .saturating_add(60_000);
    let host_grant = crate::hand::seats::sign_battle_seat_grant_for_level(
        SECRET,
        1,
        BATTLE_ROLE_HOST,
        LEVEL,
        future_ms,
    )
    .unwrap();
    let display_grant = crate::hand::seats::sign_battle_seat_grant_for_level(
        SECRET,
        0,
        BATTLE_ROLE_DISPLAY,
        LEVEL,
        future_ms,
    )
    .unwrap();
    let hero_grant =
        crate::hand::seats::sign_battle_seat_grant_for_level(SECRET, 1, "hero-3", LEVEL, future_ms)
            .unwrap();

    let payload = serde_json::json!({
        "party": [
            {
                "id": "hero-3",
                "name": "Bram Ironheart",
                "class": "fighter",
                "level": 3
            }
        ],
        "claimed_heroes": ["hero-3"],
        "encounter": {
            "title": "Skirmish at the Lantern Inn",
            "lighting": "dim",
            "surprise": "enemies_surprised",
            "enemies": [
                {
                    "id": "orrin_pike",
                    "name": "Orrin Pike",
                    "srd_statblock_id": "bandit_captain",
                    "count": 1
                },
                {
                    "id": "pikes_bruiser",
                    "name": "Pike's Bruiser",
                    "srd_statblock_id": "tough",
                    "count": 1
                },
                {
                    "id": "mystery_foe",
                    "name": "Mystery Foe",
                    "srd_statblock_id": "nonexistent_monster_xyz",
                    "count": 1
                }
            ],
            "allies": [
                {
                    "id": "nell_bracken",
                    "name": "Nell Bracken",
                    "srd_statblock_id": "commoner"
                }
            ]
        },
        "visuals": {
            "hero-3": {
                "portrait_url": "/playground/media/head-3.png?ml=abc",
                "standee_url": "/battle/standee/aaaaaaaa/hero-3.png"
            },
            "orrin_pike": {
                "portrait_url": "/playground/media/npc-portrait-orrin.png?ml=def",
                "standee_url": "/battle/standee/aaaaaaaa/orrin_pike.png",
                "visual_condition": "scarred cheek"
            }
        }
    })
    .to_string();

    let (status, body) = request_with_grant_body(
        address,
        "POST",
        "/battle/launch/aaaaaaaa",
        &payload,
        Some(&host_grant),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let reply: DevReply = serde_json::from_slice(&body).expect("dev reply");
    assert!(reply.errors.is_empty(), "{:?}", reply.errors);

    let (state_status, state_body) = request_with_grant_body(
        address,
        "GET",
        "/battle/state/aaaaaaaa",
        "",
        Some(&display_grant),
    )
    .await;
    assert_eq!(state_status, 200);
    let view: BattleView = serde_json::from_slice(&state_body).expect("battle view");

    let bram = view
        .combatants
        .iter()
        .find(|c| c.id == "hero-3")
        .expect("Bram spawned");
    assert_eq!(bram.name, "Bram Ironheart");
    assert_eq!(bram.side, df_battlefield::wire::Side::Heroes);
    let bram_vis = bram.visual.as_ref().expect("Bram visual attached");
    assert_eq!(
        bram_vis.portrait_url.as_deref(),
        Some("/playground/media/head-3.png?ml=abc")
    );
    assert_eq!(
        bram_vis.standee_url.as_deref(),
        Some("/battle/standee/aaaaaaaa/hero-3.png")
    );

    let orrin = view
        .combatants
        .iter()
        .find(|c| c.id == "orrin_pike")
        .expect("Orrin Pike spawned");
    assert_eq!(orrin.name, "Orrin Pike");
    assert_eq!(orrin.side, df_battlefield::wire::Side::Enemies);
    assert_eq!(orrin.kind, "bandit_captain");
    let orrin_vis = orrin.visual.as_ref().expect("Orrin visual attached");
    assert_eq!(
        orrin_vis.portrait_url.as_deref(),
        Some("/playground/media/npc-portrait-orrin.png?ml=def")
    );
    assert_eq!(orrin_vis.visual_condition.as_deref(), Some("scarred cheek"));

    let bruiser = view
        .combatants
        .iter()
        .find(|c| c.id == "pikes_bruiser")
        .expect("Pike's Bruiser spawned");
    assert_eq!(bruiser.kind, "tough");
    assert_eq!(bruiser.side, df_battlefield::wire::Side::Enemies);

    let mystery = view
        .combatants
        .iter()
        .find(|c| c.id == "mystery_foe")
        .expect("unknown statblock safely fell back");
    assert_eq!(mystery.kind, "bandit");
    assert_eq!(mystery.side, df_battlefield::wire::Side::Enemies);

    let nell = view
        .combatants
        .iter()
        .find(|c| c.id == "nell_bracken")
        .expect("allied NPC Nell Bracken spawned");
    assert_eq!(nell.name, "Nell Bracken");
    assert_eq!(nell.side, df_battlefield::wire::Side::Heroes);
    assert_eq!(nell.kind, "commoner");

    let (hand_status, hand_body) = request_with_grant_body(
        address,
        "GET",
        "/battle/hand/aaaaaaaa?hero=hero-3",
        "",
        Some(&hero_grant),
    )
    .await;
    assert_eq!(hand_status, 200);
    let hand_view: HandView = serde_json::from_slice(&hand_body).expect("hand view");
    assert_eq!(
        hand_view
            .visual
            .as_ref()
            .and_then(|v| v.portrait_url.as_deref()),
        Some("/playground/media/head-3.png?ml=abc")
    );
    assert!(
        !hand_view.heroes.iter().any(|h| h.id == "nell_bracken"),
        "allied NPC must not appear as a claimable human hero"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_ticks_while_waiting_on_claimed_hero_or_after_ended_do_not_bump_state_version() {
    // Emulate `scripts/hand.lua`: while hero is controlled, publish `waiting` and hold the turn;
    // once released, move and end the battle in the heroes' favour.
    let turns = TURNS
        .replace(
            "    local turn = ecs.get_resource(\"battle.turn\")",
            r#"    local turn = ecs.get_resource("battle.turn")
    local hand = ecs.get_resource("battle.hand") or {}
    if turn.active == "hero" and hand.controlled and hand.controlled["hero"] then
        hand.waiting = { id = "hero", stamp = 1, offered = {} }
        ecs.set_resource("battle.hand", hand)
        return
    elseif hand.waiting then
        hand.waiting = nil
        ecs.set_resource("battle.hand", hand)
    end"#,
        )
        .replace(
            "    turn.active = turn.active",
            r#"    if turn.active == "hero" and ecs.get(index["hero"], "Position").col >= 1 then
        ecs.set_resource("battle.state",
            { phase = "ended", winner = "heroes", reason = "enemies_defeated" })
    end
    turn.active = turn.active"#,
        );
    let (host, _folders) = host(Duration::from_millis(15), &turns);
    let host = Arc::new(host);
    let mut version_rx = host.subscribe_state_version();

    // Launch with hero pre-claimed so paced_ticks publishes the offer once, then waits idly.
    let init = crate::arena::LaunchInit {
        claimed_heroes: vec!["hero".to_owned()],
        ..Default::default()
    };
    host.start_with_launch_init(LEVEL, None, Vec::new(), init)
        .await
        .expect("arena launched");
    let arena = host.arena(LEVEL).await.expect("arena");
    // Wait for the initial offer tick to settle.
    tokio::time::sleep(Duration::from_millis(60)).await;
    let settled_version = *version_rx.borrow_and_update();
    let settled_revision = arena.revision();

    // Let several 15ms paced_ticks fire while waiting on the claimed hero.
    tokio::time::sleep(Duration::from_millis(90)).await;
    assert_eq!(
        *version_rx.borrow(),
        settled_version,
        "idle ticks waiting on a claimed hero must not bump state_version"
    );
    assert_eq!(
        arena.revision(),
        settled_revision,
        "idle ticks waiting on a claimed hero must not bump arena revision"
    );

    // Release the hero so the battle runs to phase == "ended", then verify paced_ticks parks.
    let _ = arena
        .hand(
            Some("hero".to_owned()),
            Some(crate::hand::HandInput::Release),
        )
        .await
        .expect("release hero");
    for _ in 0..100 {
        if host.outcome(LEVEL).await.ok().flatten().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(
        host.outcome(LEVEL).await.expect("outcome").is_some(),
        "battle reached ended phase"
    );
    tokio::time::sleep(Duration::from_millis(60)).await;
    let ended_version = *version_rx.borrow_and_update();
    let ended_revision = arena.revision();

    tokio::time::sleep(Duration::from_millis(90)).await;
    assert_eq!(
        *version_rx.borrow(),
        ended_version,
        "ended battle must not bump state_version on idle ticks"
    );
    assert_eq!(
        arena.revision(),
        ended_revision,
        "ended battle must not bump arena revision after parking"
    );

    // Resetting unparks paced_ticks and advances the restarted battle again.
    arena.reset().await.expect("reset arena");
    let after_reset_revision = arena.revision();
    assert!(after_reset_revision > ended_revision);
}

#[tokio::test(flavor = "multi_thread")]
async fn battle_state_route_supports_etag_not_modified_and_spend_after_id_filter() {
    use df_commerce::margin::ModelKind;

    let (host, _folders) = host(Duration::from_secs(3600), TURNS);
    let first = host
        .spend_ledger()
        .reserve(LEVEL, 460_000)
        .expect("music 1")
        .commit(crate::spend::BattleSpendCharge {
            kind: ModelKind::Music,
            level: LEVEL.to_owned(),
            clip: "c1.mp3".to_owned(),
            tier: "combat".to_owned(),
            provider: "elevenlabs".to_owned(),
            model: "music_v2".to_owned(),
            fallback_from: None,
            resolution_height_px: 0,
            duration_seconds: 90,
            supplier_micro_usd: 460_000,
            timestamp_ms: 1_000,
        });
    let second = host
        .spend_ledger()
        .reserve(LEVEL, 460_000)
        .expect("music 2")
        .commit(crate::spend::BattleSpendCharge {
            kind: ModelKind::Music,
            level: LEVEL.to_owned(),
            clip: "c2.mp3".to_owned(),
            tier: "combat".to_owned(),
            provider: "elevenlabs".to_owned(),
            model: "music_v2".to_owned(),
            fallback_from: None,
            resolution_height_px: 0,
            duration_seconds: 90,
            supplier_micro_usd: 460_000,
            timestamp_ms: 2_000,
        });
    let address = listen(dev_server_router(Arc::new(host))).await;

    // 1. Spend route filters strictly above ?after_id=.
    let (status, _, body) = get(
        address,
        &format!("/battle/spend/{LEVEL}?after_id={}", first.id),
    )
    .await;
    assert_eq!(status, 200);
    let filtered: crate::spend::BattleSpendList = serde_json::from_slice(&body).expect("spend");
    assert_eq!(filtered.records.len(), 1);
    assert_eq!(filtered.records[0].id, second.id);

    // 2. State route returns ETag on 200 and 304 Not Modified on matching If-None-Match.
    let raw_exchange = |extra_header: String| async move {
        let mut stream = TcpStream::connect(address).await.expect("connect");
        let req = format!(
            "GET /battle/state/{LEVEL} HTTP/1.1\r\n\
             Host: {address}\r\n\
             {extra_header}\
             Connection: close\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await.expect("write");
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.expect("read");
        String::from_utf8_lossy(&buf).into_owned()
    };
    let first_resp = raw_exchange(String::new()).await;
    assert!(first_resp.starts_with("HTTP/1.1 200 "));
    let etag = first_resp
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("etag")
                .then(|| value.trim().to_owned())
        })
        .expect("battle state response includes ETag");
    let second_resp = raw_exchange(format!("If-None-Match: {etag}\r\n")).await;
    assert!(
        second_resp.starts_with("HTTP/1.1 304 "),
        "unchanged battle state answers 304 Not Modified, got: {second_resp}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn custom_model_routes_validate_serve_and_clear_on_stop() {
    const SECRET: &str = "0123456789abcdef-custom-model-route-secret";
    let seats: Arc<dyn HeroSeats> = Arc::new(SignedBattleSeats::new(Some(SECRET)));
    let (host, folders) = host_with_seats(Duration::from_secs(3600), TURNS, seats);
    // Copy skeletons.json into the test assets directory so Mixamo rig validation runs.
    let repo_models = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models");
    let skeletons_bytes = std::fs::read(repo_models.join("skeletons.json")).expect("skeletons");
    let dest = folders[2].path().join("models/skeletons.json");
    std::fs::create_dir_all(dest.parent().expect("parent")).expect("mkdir");
    std::fs::write(&dest, skeletons_bytes).expect("write skeletons");
    let maren_glb = std::fs::read(repo_models.join("maren/maren-rigged.glb")).expect("maren glb");

    let host = Arc::new(host);
    let address = listen(play_router(Arc::clone(&host))).await;
    let future_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .saturating_add(60_000);
    let host_grant = sign_battle_seat_grant(SECRET, 1, BATTLE_ROLE_HOST, future_ms).unwrap();

    let post_bytes = |path: String, body: Vec<u8>, grant: Option<String>| async move {
        let mut stream = TcpStream::connect(address).await.expect("connect");
        let grant_line = grant.map_or_else(String::new, |token| {
            format!("{BATTLE_SEAT_GRANT_HEADER}: {token}\r\n")
        });
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\n\
             Content-Type: model/gltf-binary\r\n{grant_line}\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).await.expect("write head");
        stream.write_all(&body).await.expect("write body");
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.expect("read");
        let status: u16 = String::from_utf8_lossy(&response[9..12])
            .parse()
            .expect("status");
        (status, response)
    };

    // Unauthenticated upload is rejected (403).
    let (status, _) = post_bytes(
        format!("/battle/model/{LEVEL}/hero-1"),
        maren_glb.clone(),
        None,
    )
    .await;
    assert_eq!(status, 403);

    // Invalid GLB bytes with host grant are rejected (400).
    let (status, _) = post_bytes(
        format!("/battle/model/{LEVEL}/hero-1"),
        b"bad-bytes".to_vec(),
        Some(host_grant.clone()),
    )
    .await;
    assert_eq!(status, 400);

    // Valid Mixamo GLB upload succeeds (200) and serves back at `.glb` with model/gltf-binary.
    let (status, upload_resp) = post_bytes(
        format!("/battle/model/{LEVEL}/hero-1"),
        maren_glb.clone(),
        Some(host_grant),
    )
    .await;
    assert_eq!(status, 200);
    let upload_text = String::from_utf8_lossy(&upload_resp);
    assert!(
        upload_text.contains(&format!("/battle/model/{LEVEL}/hero-1.glb")),
        "response should carry model_url: {upload_text}"
    );

    let (get_status, content_type, served_bytes) =
        get(address, &format!("/battle/model/{LEVEL}/hero-1.glb")).await;
    assert_eq!(get_status, 200);
    assert_eq!(content_type, "model/gltf-binary");
    assert_eq!(served_bytes, maren_glb);

    // Stopping the battle clears custom models for that level.
    host.stop(LEVEL).await;
    let (after_stop_status, _, _) =
        get(address, &format!("/battle/model/{LEVEL}/hero-1.glb")).await;
    assert_eq!(after_stop_status, 404);
}

async fn get_with_headers(
    address: std::net::SocketAddr,
    path: &str,
    extra_headers: &[(&str, &str)],
) -> (u16, String, Vec<u8>) {
    let mut stream = TcpStream::connect(address).await.expect("connect");
    let mut head = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n");
    for (name, value) in extra_headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("Connection: close\r\n\r\n");
    stream.write_all(head.as_bytes()).await.expect("write");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.expect("read");
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("header split");
    let header_text = String::from_utf8_lossy(&raw[..split]).into_owned();
    let status: u16 = header_text[9..12].parse().expect("status");
    let body = raw[split + 4..].to_vec();
    (status, header_text, body)
}

fn extract_header_value(headers: &str, name: &str) -> Option<String> {
    let needle = format!("{}:", name.to_ascii_lowercase());
    headers.lines().find_map(|line| {
        let lower = line.to_ascii_lowercase();
        lower
            .starts_with(&needle)
            .then(|| line[needle.len()..].trim().to_owned())
    })
}

#[tokio::test]
async fn weapons_route_enforces_manifest_allowlist_and_serves_immutable_cache_and_etag_304() {
    let (host, [_levels, _package, assets]) = host(Duration::from_secs(60), TURNS);
    let manifest_json = r#"{
        "meshes": {
            "longsword": {
                "file": "longsword.glb",
                "meta": {
                    "id": "longsword",
                    "class": "one_handed_blade",
                    "length_m": 1.04,
                    "primary_grip_m": [0.0, 0.0, 0.0],
                    "tip_offset_m": [0.0, 0.88, 0.0],
                    "grip_cant_deg": 14.0,
                    "default_active_socket": "right_hand",
                    "default_stow_socket": "left_hip"
                }
            }
        },
        "aliases": {}
    }"#;
    write(assets.path(), "weapons/manifest.json", manifest_json);
    write(assets.path(), "weapons/longsword.glb", "glTF-weapon-bytes");
    write(assets.path(), "weapons/secret.glb", "unlisted-secret");

    let address = listen(play_router(Arc::new(host))).await;

    // Manifest serves with no-cache + ETag and answers 304 on If-None-Match.
    let (status, hdrs, _) = get_with_headers(address, "/battle/weapons/manifest.json", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(
        extract_header_value(&hdrs, "cache-control").as_deref(),
        Some("no-cache")
    );
    let manifest_etag = extract_header_value(&hdrs, "etag").expect("manifest etag");
    let (status_304, _, body_304) = get_with_headers(
        address,
        "/battle/weapons/manifest.json",
        &[("If-None-Match", &manifest_etag)],
    )
    .await;
    assert_eq!(status_304, 304);
    assert!(body_304.is_empty());

    // Listed weapon GLB serves with immutable 24h Cache-Control + ETag + 304.
    let (status, hdrs, body) =
        get_with_headers(address, "/battle/weapons/longsword.glb", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(body, b"glTF-weapon-bytes");
    assert_eq!(
        extract_header_value(&hdrs, "cache-control").as_deref(),
        Some("public, max-age=86400, immutable")
    );
    let glb_etag = extract_header_value(&hdrs, "etag").expect("glb etag");
    let (status_304, _, _) = get_with_headers(
        address,
        "/battle/weapons/longsword.glb",
        &[("If-None-Match", &glb_etag)],
    )
    .await;
    assert_eq!(status_304, 304);

    // Unlisted files and path traversal are strictly refused with 404.
    let (unlisted, _, _) = get_with_headers(address, "/battle/weapons/secret.glb", &[]).await;
    assert_eq!(unlisted, 404);
    let (traversal, _, _) =
        get_with_headers(address, "/battle/weapons/../scripts/encounter.lua", &[]).await;
    assert_eq!(traversal, 404);
}

#[tokio::test]
async fn static_battle_assets_serve_cache_control_and_304_instead_of_no_store() {
    let (host, [_levels, _package, _assets]) = host(Duration::from_secs(60), TURNS);
    let address = listen(play_router(Arc::new(host))).await;

    // Static WASM package file gets public max-age=3600 + ETag + 304 (never no-store).
    let (status, hdrs, _) = get_with_headers(address, "/pkg/df_battlefield_bg.wasm", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(
        extract_header_value(&hdrs, "cache-control").as_deref(),
        Some("public, max-age=3600")
    );
    let wasm_etag = extract_header_value(&hdrs, "etag").expect("wasm etag");
    let (status_304, _, _) = get_with_headers(
        address,
        "/pkg/df_battlefield_bg.wasm",
        &[("If-None-Match", &wasm_etag)],
    )
    .await;
    assert_eq!(status_304, 304);

    // HTML entrypoint revalidates with no-cache + ETag + 304.
    let (page_status, page_hdrs, _) = get_with_headers(address, "/", &[]).await;
    assert_eq!(page_status, 200);
    assert_eq!(
        extract_header_value(&page_hdrs, "cache-control").as_deref(),
        Some("no-cache")
    );
    let page_etag = extract_header_value(&page_hdrs, "etag").expect("page etag");
    let (page_304, _, _) = get_with_headers(address, "/", &[("If-None-Match", &page_etag)]).await;
    assert_eq!(page_304, 304);
}
