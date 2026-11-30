//! The production host has no durable world owner yet, so it does not start: it never listens and
//! refuses every change of the world. Its own test binary; it compiles only for the release shape
//! (`cargo test -p df-table-host --no-default-features --test production_owner`).
#![cfg(all(not(feature = "dev-surfaces"), not(feature = "unowned-world")))]

use df_table_host::options::parse_serve_options;
use df_table_host::serve::{ServeError, run_serve_until};

#[tokio::test]
async fn a_production_host_with_no_world_owner_refuses_to_start_with_a_typed_error() {
    let directory = tempfile::tempdir().expect("a directory");
    let mut options = parse_serve_options(&[]).expect("the defaults parse");
    options.telemetry_root = Some(directory.path().join("telemetry"));
    options.players_port = Some(0);
    options.echoes_lines = false;

    let refused = run_serve_until(options, |_| {}, std::future::pending()).await;

    let error = refused.expect_err("the host does not start");
    assert!(matches!(error, ServeError::NoWorldOwner), "{error}");
    assert_eq!(error.exit_code(), 66, "a non-zero exit, as a refusal of the engine's");
}
