//! The production host (`--no-default-features`) opens hero creation: its player listener serves
//! the look studio's start form and the seat's build routes, so a phone on the shipped host can
//! make a hero. It compiles only without the `dev-surfaces` feature:
//! `cargo test -p df-table-host --no-default-features --features unowned-world --test production_creation`.
#![cfg(all(not(feature = "dev-surfaces"), feature = "unowned-world"))]

#[path = "support/host.rs"]
mod host;
mod support;

use self::host::{answer_of, start_host};
use self::support::release_package_of;

#[tokio::test(flavor = "multi_thread")]
async fn the_production_host_serves_the_hero_start_form_and_the_build_routes() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(directory.path(), 8);
    let (_stop, interrupt) = tokio::sync::oneshot::channel();
    let (port, _announced, serving) = start_host(directory.path(), package, interrupt).await;

    // The start form is the look studio's: answered, never `studio_closed`.
    let (status, body) = answer_of(port, "GET", df_playground::path::PLAY_LOOK_START).await;
    assert_eq!(status, 200, "{body}");
    let form: serde_json::Value = serde_json::from_str(&body).expect("a start form");
    let species = form
        .pointer("/value/species")
        .and_then(|species| species.as_array())
        .unwrap_or_else(|| panic!("the start form lists species: {body}"));
    let classes = form
        .pointer("/value/classes")
        .and_then(|classes| classes.as_array())
        .unwrap_or_else(|| panic!("the start form lists classes: {body}"));
    assert_eq!(species.len(), 9, "the nine SRD species: {body}");
    assert_eq!(classes.len(), 12, "the twelve SRD classes: {body}");

    // The seat's look and build routes are there: a phone with no seat key is refused by the
    // route (a typed refusal), not answered 404 as an address the host does not serve.
    for path in [
        df_playground::path::PLAY_LOOK,
        df_playground::path::PLAY_CREATION,
    ] {
        let (status, body) = answer_of(port, "GET", path).await;
        assert_ne!(status, 404, "{path}: {body}");
        assert!(!body.contains("studio_closed"), "{path}: {body}");
    }
    serving.abort();
}
