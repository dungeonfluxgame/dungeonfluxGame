//! `serve` drains and stops the telemetry store it composed even when it cannot listen, so the
//! records written before the failure reach the store. Its own test binary, because `run_serve`
//! makes its log the process's audit sink.

#![cfg(feature = "dev-surfaces")]

use std::sync::Mutex;

use df_table_host::options::ServeOptions;
use df_table_host::serve::{ServeError, run_serve};
use df_telemetry::{DiagnosticReader, QueryFilter};

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_port_in_use_still_drains_the_records_written_before_it_to_the_store() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let root = directory.path().join("telemetry");
    let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a port to take");
    let port = taken.local_addr().expect("its address").port();
    let options = ServeOptions {
        port,
        // No kind directory, so serving records one `reload_rejected` before it listens.
        kind_directory: directory.path().join("no-kinds"),
        playground_directory: directory.path().join("playground"),
        package_directory: directory.path().join("pkg"),
        telemetry_root: Some(root.clone()),
        players_port: None,
        scenario: None,
        scenario_shell: None,
        engine_store: None,
        world_bible: None,
        placement: None,
        records_moves: false,
        echoes_lines: false,
        dev_playground: false,
    };
    let announced = Mutex::new(Vec::new());

    let served = run_serve(options, |line| {
        announced.lock().expect("the lock").push(line.to_owned());
    })
    .await;

    assert!(
        matches!(served, Err(ServeError::Listen { port: refused, .. }) if refused == port),
        "{served:?}"
    );
    let announced = announced.into_inner().expect("the lock");
    assert!(
        !announced
            .iter()
            .any(|line| line.contains("telemetry store")),
        "the store confirmed every record: {announced:?}"
    );
    let mut reader = DiagnosticReader::open(&root).expect("a read-only reader");
    let page = reader
        .query(&QueryFilter::default(), 0, 100)
        .expect("a page");
    // Exactly what the host wrote before it tried to listen, in order: the rejected kinds (a table
    // event), then the two audit lines the host writes at start, which reach the store through the
    // log's tap like every other line.
    let expected = [
        "CANVAS reload_rejected errors=1",
        "HOST shared_path composed=true root_set=true",
        "PLAYGROUND settings_restored source=defaults",
    ];
    assert_eq!(page.records.len(), expected.len());
    for (record, line) in page.records.iter().zip(expected) {
        assert!(contains(&record.otlp, line), "{line}");
    }
    drop(taken);
}
