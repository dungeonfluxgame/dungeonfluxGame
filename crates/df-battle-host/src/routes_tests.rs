use std::sync::Arc;

use df_battlefield::wire::{BattleView, GridSource, LevelList};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::catalog::LevelCatalog;
use crate::catalog_tests::catalog_directory;
use crate::roster::default_roster;
use crate::routes::{BattleHost, router};

/// A host over the test catalog, listening on a free loopback port.
async fn serve() -> (std::net::SocketAddr, tempfile::TempDir, tempfile::TempDir) {
    let levels = catalog_directory();
    let package = tempfile::tempdir().expect("temporary folder");
    std::fs::write(package.path().join("index.html"), "<!doctype html>page").expect("page");
    std::fs::write(package.path().join("df_battlefield_bg.wasm"), b"\0asm").expect("module");
    let catalog = LevelCatalog::load(levels.path()).expect("a catalog");
    let host = BattleHost::stage(catalog, &default_roster(), 1, package.path().to_owned());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("an address");
    tokio::spawn(async move { axum::serve(listener, router(Arc::new(host))).await });
    (address, levels, package)
}

/// The status, content type and body of `GET path`.
async fn get(address: std::net::SocketAddr, path: &str) -> (u16, String, Vec<u8>) {
    let mut stream = TcpStream::connect(address).await.expect("connected");
    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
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

#[tokio::test]
async fn the_page_package_levels_and_level_files_are_served() {
    let (address, _levels, _package) = serve().await;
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

#[tokio::test]
async fn the_battle_state_has_every_combatant_on_an_open_square() {
    let (address, _levels, _package) = serve().await;
    let (status, content_type, body) = get(address, "/battle/state/aaaaaaaa").await;
    assert_eq!((status, content_type.as_str()), (200, "application/json"));
    let battle: BattleView = serde_json::from_slice(&body).expect("a battle view");
    assert_eq!(battle.level, "aaaaaaaa");
    // No voxels in the test level: a flat grid over its 10 m bounds.
    assert_eq!(battle.grid.source, GridSource::Flat);
    assert_eq!((battle.grid.cols, battle.grid.rows), (7, 7));
    assert_eq!(battle.combatants.len(), 5);
    for combatant in &battle.combatants {
        assert!(
            battle.grid.is_open(combatant.col, combatant.row),
            "{combatant:?}"
        );
    }
    assert_eq!(battle.round, 1);
    assert!(battle.active.is_some());
    assert_eq!(get(address, "/battle/state/cccccccc").await.0, 404);
}
