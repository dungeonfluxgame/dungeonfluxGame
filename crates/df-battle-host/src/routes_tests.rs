use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use df_battlefield::wire::{BattleView, DevReply, GridSource, LevelList};

use crate::catalog::LevelCatalog;
use crate::catalog_tests::catalog_directory;
use crate::hand::seats::{
    BATTLE_ROLE_DISPLAY, BATTLE_ROLE_HOST, BATTLE_SEAT_GRANT_HEADER, HeroSeats, OpenSeats,
    SignedBattleSeats, sign_battle_seat_grant,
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
