//! The production host owns exactly one listener, the player listener. Every listener the host
//! binds is announced as it is bound (`listener role=.. port=..`), and the system is asked which
//! sockets this process listens on, so a bind the host did not announce is found too; the options
//! the test names are the only way to ask the host for another listener, and it names every one
//! of them so a port option cannot appear unnoticed. It compiles only without the `dev-surfaces`
//! feature: `cargo test -p df-table-host --no-default-features --features unowned-world --test production_listeners`.
#![cfg(all(not(feature = "dev-surfaces"), feature = "unowned-world"))]

mod support;

#[cfg(unix)]
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use df_table_host::options::{ServeOptions, parse_serve_options};
use df_table_host::serve::run_serve_until;

use self::support::{release_package_of, repository_playground};

const PHONE_PAGE_PREFIX: &str = "phone page: http://";

/// The port of each TCP socket this process is listening on, as the system reports them for its
/// own id (a listening socket has no remote port), one entry per socket, so two sockets on one
/// port are two entries.
#[cfg(windows)]
fn listening_ports() -> Vec<u16> {
    let query = format!(
        concat!(
            "Get-NetTCPConnection -OwningProcess {} -ErrorAction SilentlyContinue | ",
            "Where-Object {{ $_.RemotePort -eq 0 }} | ForEach-Object {{ $_.LocalPort }}"
        ),
        std::process::id()
    );
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &query])
        .output()
        .expect("powershell runs");
    let mut ports: Vec<u16> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect();
    ports.sort_unstable();
    ports
}

/// The port of each TCP socket this process is listening on: the listening sockets of the system
/// whose inode is one of this process's open files, one entry per socket.
#[cfg(unix)]
fn listening_ports() -> Vec<u16> {
    let held: BTreeSet<String> = std::fs::read_dir("/proc/self/fd")
        .expect("the process's files")
        .filter_map(|entry| std::fs::read_link(entry.ok()?.path()).ok())
        .filter_map(|target| {
            let target = target.to_string_lossy().into_owned();
            target
                .strip_prefix("socket:[")
                .and_then(|inode| inode.strip_suffix(']'))
                .map(str::to_owned)
        })
        .collect();
    let mut ports = Vec::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let text = std::fs::read_to_string(table).expect("the socket table");
        for line in text.lines().skip(1) {
            let columns: Vec<&str> = line.split_whitespace().collect();
            // Column 1 is `address:port` in hexadecimal, column 3 the state (0A: listening) and
            // column 9 the socket's inode.
            if let [_, local, _, "0A", _, _, _, _, _, inode, ..] = columns.as_slice()
                && held.contains(*inode)
                && let Some(port) = local.rsplit(':').next()
                && let Ok(port) = u16::from_str_radix(port, 16)
            {
                ports.push(port);
            }
        }
    }
    ports.sort_unstable();
    ports
}

#[tokio::test(flavor = "multi_thread")]
async fn the_host_owns_exactly_one_listener_and_it_is_the_player_listener() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let mut options = parse_serve_options(&[]).expect("the defaults parse");
    // Every option the host has is named here: a second listener's port would have to be one.
    let ServeOptions {
        kind_directory: _,
        playground_directory: _,
        package_directory: _,
        telemetry_root: _,
        players_port: _,
        world_bible: _,
        placement: _,
        records_moves: _,
        echoes_lines: _,
    } = options.clone();
    options.kind_directory = directory.path().join("no-kinds");
    options.playground_directory = repository_playground();
    options.package_directory = release_package_of(directory.path(), 8);
    options.players_port = Some(0);
    options.telemetry_root = Some(directory.path().join("telemetry"));
    options.echoes_lines = false;
    let announced = Arc::new(Mutex::new(Vec::<String>::new()));
    let heard = Arc::clone(&announced);
    let (stop, interrupt) = tokio::sync::oneshot::channel::<()>();
    let serving = tokio::spawn(run_serve_until(
        options,
        move |line| heard.lock().expect("the lock").push(line.to_owned()),
        async move {
            let _ = interrupt.await;
            Ok(())
        },
    ));
    let player_port = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let link = announced
                .lock()
                .expect("the lock")
                .iter()
                .find_map(|line| line.strip_prefix(PHONE_PAGE_PREFIX).map(str::to_owned));
            if let Some(link) = link {
                let authority = link.split('/').next().expect("an authority");
                return authority
                    .rsplit(':')
                    .next()
                    .and_then(|port| port.parse::<u16>().ok())
                    .expect("a port in the phone page link");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the player listener announces its phone page");

    // The system lists every socket this process listens on, announced or not: the player
    // listener's one socket is the only one.
    assert_eq!(listening_ports(), vec![player_port]);
    // Every listener the host owns is announced as it is bound: exactly one, the player listener.
    let listeners: Vec<String> = announced
        .lock()
        .expect("the lock")
        .iter()
        .filter(|line| line.starts_with("listener "))
        .cloned()
        .collect();
    assert_eq!(
        listeners,
        vec![format!("listener role=players port={player_port}")]
    );
    // And that listener answers.
    let reached = tokio::net::TcpStream::connect(("127.0.0.1", player_port)).await;
    assert!(reached.is_ok(), "the player port accepts connections");
    stop.send(()).expect("the host waits for the interrupt");
    assert_eq!(serving.await.expect("the task ends"), Ok(()));
}
