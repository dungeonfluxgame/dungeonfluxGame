//! The production host's audit lines reach the durable telemetry store: a line the host writes
//! itself and a line a library writes through df-observe both land in `telemetry.sqlite3`. Its own
//! test binary, because the libraries' audit sink is one per process. It compiles only without
//! the `dev-surfaces` feature:
//! `cargo test -p df-table-host --no-default-features --features unowned-world --test production_telemetry`.
#![cfg(all(not(feature = "dev-surfaces"), feature = "unowned-world"))]

#[path = "support/host.rs"]
mod host;
mod support;

use std::time::Duration;

use df_telemetry::{DiagnosticReader, QueryFilter};

use self::host::{answer_of, start_host};
use self::support::release_package_of;

/// Whether any committed record of the store under `root` holds `needle` in its body.
fn store_holds(root: &std::path::Path, needle: &str) -> bool {
    let mut reader = DiagnosticReader::open(root).expect("a read-only reader");
    let mut after = 0;
    loop {
        let page = reader
            .query(&QueryFilter::default(), after, 100)
            .expect("a page");
        if page.records.is_empty() {
            return false;
        }
        if page.records.iter().any(|record| {
            record
                .otlp
                .windows(needle.len())
                .any(|bytes| bytes == needle.as_bytes())
        }) {
            return true;
        }
        after = page.next_cursor;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_audit_line_and_a_library_audit_line_both_land_in_the_durable_store() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(directory.path(), 8);
    let (stop, interrupt) = tokio::sync::oneshot::channel();
    let (port, _announced, serving) = start_host(directory.path(), package, interrupt).await;
    // The host writes its own lines as it starts and stops; a library writes one through
    // df-observe while it runs.
    assert_eq!(answer_of(port, "GET", "/play").await.0, 200);
    assert_ne!(answer_of(port, "POST", "/play/hello").await.0, 404);
    df_observe::record_audit_line(
        "library_marker",
        "LIBRARYMARKER one audit line of a library".to_owned(),
    );

    stop.send(())
        .expect("the host is waiting for the interrupt");
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), serving)
            .await
            .expect("the host stops")
            .expect("the task ends"),
        Ok(())
    );

    let root = directory.path().join("telemetry");
    assert!(
        store_holds(&root, "LIBRARYMARKER"),
        "the library's line is in the store"
    );
    assert!(
        store_holds(&root, "shared_path"),
        "the host's own HOST shared_path line is in the store"
    );
    assert!(
        store_holds(&root, "clock_stopped"),
        "the clock's last line, written as it stopped, is in the store: it stopped before the drain"
    );
    assert!(
        store_holds(&root, "SEAT asks_seeded"),
        "a startup line the host wrote after the store was composed is in the store"
    );
}
