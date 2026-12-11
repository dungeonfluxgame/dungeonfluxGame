//! The native host of the table engine, starting with the blank canvas.
//!
//! The host owns everything with an `.await`, a file or a socket: it loads kind files, serves the
//! developer API and the debugging view on the loopback address, and runs the command line that
//! drives them. All state and every rule lives in `df-table`.
//!
//! To run it: `cargo run -p df-table-host --bin df-table -- serve` starts the canvas (the kind
//! directory defaults to `assets/canvas/kinds`, relative to where it is started), and
//! `df-table dev help` lists the commands that drive it. A typical loop is to edit a kind file,
//! run `df-table dev reload`, and spawn elements with `df-table dev spawn` or a `script` file.
//!
//! Reading order for a newcomer, following one command from the terminal to the viewer:
//! `command` (parse the words) -> `dev` (send them) -> `client` (the socket) -> `guard` and
//! `server` (accept them; `playground` serves the playground's files) -> `request` (words to a
//! typed effect) -> `df_table::canvas` (apply and record) -> `sink` and `event_log` (keep the
//! line) -> `view` and `render` (draw it). `wire` holds the types both sides share.
//!
//! The dev route convention (`planning/coding-style.md`, "Dev routes and CLI") is being adopted,
//! not yet true everywhere. The routes that change what the playground shows answer the shared
//! envelope, `dev_http::DevReply`, through `dev_http::reply`. The engine, director, scene, cast,
//! locate and imagegen routes read bodies with `dev_http::parse_body` and their CLIs call through
//! `dev_client`, but each still keeps its own reply type. The canvas, reload, fixture and media
//! routes answer `DevReply<wire::Changed, _>`; only the guard's refusal is still `wire::Reply`.
//!
//! The `dev-surfaces` feature (on by default) holds the loopback developer API, its routes, the
//! phone-link page, the seat dev routes, the `dev` command line and the scenario option. The
//! shipped host is built without it (`--no-default-features`) and serves only the player
//! listener; see `serve` and `options`.
//!
//! Differences from section O of the plan are listed in the `df-table` crate docs. The host has no
//! player surfaces yet: this is the workbench the machines and pipeline plug into.

#![forbid(unsafe_code)]

/// What `df-table build-profile` prints: `production` for the build without the developer API,
/// `development` for the one with it. The placer runs only a binary that prints `production`
/// (`planning/hosted-placement.md` 2.4, `NotProduction`).
#[cfg(not(feature = "dev-surfaces"))]
pub const BUILD_PROFILE: &str = "production";
/// What `df-table build-profile` prints: see the production build's constant.
#[cfg(feature = "dev-surfaces")]
pub const BUILD_PROFILE: &str = "development";

pub mod adapters;
mod atomic_file;
pub mod audio_cost;
pub mod battle_bridge;
mod battle_proxy;
pub mod battle_session;
mod blocking;
pub mod broker;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub mod cast;
#[cfg(feature = "dev-surfaces")]
pub mod client;
#[cfg(not(feature = "dev-surfaces"))]
#[allow(dead_code, unused_imports, reason = "developer-only code")]
pub(crate) mod client;
#[cfg(feature = "dev-surfaces")]
pub mod command;
#[cfg(not(feature = "dev-surfaces"))]
#[allow(dead_code, unused_imports, reason = "developer-only code")]
pub(crate) mod command;
pub mod control;
pub mod creation;
pub mod credentials;
pub mod custody;
pub mod descriptor;
#[cfg(feature = "dev-surfaces")]
pub mod dev;
#[cfg(not(feature = "dev-surfaces"))]
mod dev;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod dev_client;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod dev_http;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub mod director;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub mod engine;
pub mod environment;
pub mod event_log;
#[cfg(feature = "dev-surfaces")]
pub mod fixture_host;
pub mod forge;
pub mod grpc;
pub mod guard;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub mod imagegen;
pub mod io_cause;
pub mod kind_files;
pub mod limits;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub mod locate;
pub mod look;
pub mod machine_wire;
pub mod mcp;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod media_ingest;
pub mod media_library;
mod media_links;
mod media_range;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod media_store;
mod media_upload;
pub mod movement;
pub mod music;
pub mod narrative;
pub mod observe;
pub mod options;
pub mod owner_latency;
pub mod persona;
pub mod player;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub mod playground;
pub mod release;
pub mod render;
#[cfg(feature = "dev-surfaces")]
pub mod repl;
pub mod report;
pub mod request;
pub mod rules_gate;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub mod scene_builder;
pub mod seat;
mod seat_pages;
pub mod serve;
pub mod server;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub mod services;
pub mod sessions;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub mod shown_scene;
pub mod sink;
pub mod speech;
pub mod spend;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub mod state;
pub mod tempo;
pub mod text;
mod video_container;
pub mod view;
pub mod wire;
pub mod world;

#[cfg(test)]
mod atomic_file_tests;
#[cfg(test)]
mod blocking_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod boot_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod camera_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod client_tests;
#[cfg(test)]
mod command_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod contract_tests;
#[cfg(test)]
mod credentials_tests;
#[cfg(test)]
mod custody_tests;
#[cfg(test)]
mod descriptor_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod dev_http_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod dev_playground_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod dev_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod echo_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod environment_tests;
#[cfg(test)]
mod event_log_tests;
#[cfg(test)]
mod fixture_contract_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod frame_tests;
#[cfg(test)]
mod guard_tests;
#[cfg(test)]
mod kind_files_tests;
#[cfg(test)]
mod machine_wire_tests;
#[cfg(test)]
mod mcp_tests;
#[cfg(test)]
mod media_range_tests;
#[cfg(test)]
mod media_store_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod media_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod media_upload_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod motion_command_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod options_tests;
#[cfg(test)]
mod owner_latency_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod player_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod playground_atomic_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod playground_control_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod playground_tests;
#[cfg(test)]
mod projection_samples;
#[cfg(test)]
mod release_tests;
#[cfg(test)]
mod render_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod repl_tests;
#[cfg(test)]
mod report_tests;
#[cfg(test)]
mod request_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod rotation_command_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod round_two_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod scene_command_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod scene_home_configure_host_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod scene_home_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod scene_lobby_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod scene_transition_tests;
#[cfg(test)]
mod seat_pages_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod seat_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod server_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod sink_tests;
#[cfg(test)]
mod starter_kinds_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod test_support;
#[cfg(all(test, feature = "dev-surfaces"))]
mod ui_scene_tests;
#[cfg(test)]
mod video_container_tests;
#[cfg(test)]
mod video_fixtures;
#[cfg(all(test, feature = "dev-surfaces"))]
mod video_library_tests;
#[cfg(test)]
mod wire_tests;
