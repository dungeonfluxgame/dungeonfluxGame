//! The control listener of a placed host: `GET /control/status` behind the HMAC, on controlled
//! clocks, and nothing else. The portal's side is the fake in `support/placed_frame.rs`.

#[path = "support/placed_frame.rs"]
mod placed_frame;

use std::sync::{Arc, Mutex};

use tokio::net::TcpListener;

use df_campaign::clock::{FakeClock, FakeMonotonicClock};
use df_campaign::table_link::callback::ControlNonceCache;
use df_campaign::table_link::descriptor::SessionPhase;
use df_campaign::table_link::status::{RunState, StartExit, StartPhase};
use df_campaign::table_link::token::ControlKey;
use df_table_host::control::{
    AuditSink, ControlState, PlacedStatus, Readiness, STATUS_PATH, serve,
};
use df_table_host::custody::{CustodyMode, CustodyPaths};
use df_table_host::descriptor::PlacedStart;
use df_table_host::options::PlacedOptions;
use df_table_host::player::StopSignals;
use df_table_host::release::ReleaseSeal;

use self::placed_frame::{PortalFake, expected, frame};

const NOW_S: u64 = 1_000_000;

struct Control {
    portal: PortalFake,
    status: Arc<PlacedStatus>,
    audit: Arc<Mutex<Vec<String>>>,
    clock: FakeClock,
    monotonic: FakeMonotonicClock,
    start: PlacedStart,
    _serving: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl Control {
    fn refusals(&self) -> Vec<String> {
        self.audit.lock().expect("the lock").clone()
    }
}

/// A control listener over a placed start, on clocks the test moves, with a nonce cache of
/// `capacity`.
async fn control(capacity: usize) -> Control {
    let options = PlacedOptions::new(
        expected(),
        "127.0.0.1:0".parse().expect("an address"),
        "127.0.0.1:0".parse().expect("an address"),
        std::path::PathBuf::from("release.json"),
        CustodyMode::Preview,
    )
    .expect("loopback addresses");
    let bytes = frame("http://127.0.0.1:7100");
    let start = PlacedStart::begin(&bytes[..], &options, CustodyPaths::system())
        .await
        .expect("the placed start");
    let status = Arc::new(PlacedStatus::new(
        &start,
        ReleaseSeal {
            revision: "release-1".to_owned(),
            assets_digest: "a1".repeat(32),
        },
    ));
    let clock = FakeClock::at(NOW_S * 1_000);
    let monotonic = FakeMonotonicClock::new();
    let audit = Arc::new(Mutex::new(Vec::new()));
    let recorder = Arc::clone(&audit);
    let sink: AuditSink = Arc::new(move |line| recorder.lock().expect("the lock").push(line));
    let state = ControlState::new(
        start.descriptor.control_key.duplicate(),
        Arc::clone(&status),
        Arc::new(clock.clone()),
        ControlNonceCache::new(capacity, Box::new(monotonic.clone())),
        sink,
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let port = listener.local_addr().expect("an address").port();
    let serving = tokio::spawn(serve(listener, Arc::new(state), StopSignals::never()));
    Control {
        portal: PortalFake::new(port),
        status,
        audit,
        clock,
        monotonic,
        start,
        _serving: serving,
    }
}

#[tokio::test]
async fn a_signed_status_request_gets_the_report_of_the_placement() {
    let control = control(64).await;
    let report = control.portal.status(NOW_S, 1).await;
    let descriptor = &control.start.descriptor;
    assert_eq!(report.placement_id, descriptor.placement_id);
    assert_eq!(report.generation, descriptor.generation);
    assert_eq!(report.session, descriptor.session);
    assert_eq!(report.campaign, descriptor.campaign);
    assert_eq!(report.invocation_id, control.start.invocation_id);
    assert_eq!(report.revision, "release-1");
    assert_eq!(report.fault, None);
    assert_eq!(control.refusals(), Vec::<String>::new());
}

#[tokio::test]
async fn the_host_is_never_ready_until_the_runner_composes_it() {
    let control = control(64).await;
    let report = control.portal.status(NOW_S, 1).await;
    assert_eq!(control.status.readiness(), Readiness::AwaitingRunner);
    assert!(!report.engine);
    assert_eq!(report.run, RunState::AwaitingClaim {});
    assert_eq!(report.start_phase, StartPhase::Idle);
    for phase in [
        SessionPhase::Lobby,
        SessionPhase::Preparing,
        SessionPhase::Active,
        SessionPhase::Ended,
    ] {
        assert!(!report.run.is_ready_for(phase), "{phase:?}");
        assert!(!report.run.matches_terminal(phase), "{phase:?}");
    }
    // The release's digest is bound; the catalog's is not (S5), so it is empty and equals no
    // digest the portal holds.
    assert_eq!(report.assets_digest, "a1".repeat(32));
    assert!(report.catalog_digest.is_empty());
    assert_eq!((report.links_generation, report.members_revision), (0, 0));
}

#[tokio::test]
async fn a_typed_fault_after_the_listener_exists_rides_in_the_report_and_the_first_stands() {
    let control = control(64).await;
    control.status.set_fault(StartExit::StoreFault);
    control.status.set_fault(StartExit::FenceLost);
    assert_eq!(
        control.portal.status(NOW_S, 1).await.fault,
        Some(StartExit::StoreFault)
    );
}

#[tokio::test]
async fn every_unauthenticated_request_is_refused_and_recorded_without_its_values() {
    let control = control(64).await;
    let portal = &control.portal;
    // No header.
    assert_eq!(portal.send("GET", STATUS_PATH, None).await.0, 401);
    // Signed with another key.
    let other = PortalFake {
        port: portal.port,
        key: ControlKey::from_bytes([9; 32]),
        host: None,
    };
    let forged = other.sign("GET", STATUS_PATH, NOW_S, 2);
    assert_eq!(portal.send("GET", STATUS_PATH, Some(&forged)).await.0, 401);
    // The same authorization twice: the second is a replay.
    let once = portal.sign("GET", STATUS_PATH, NOW_S, 3);
    assert_eq!(portal.send("GET", STATUS_PATH, Some(&once)).await.0, 200);
    assert_eq!(portal.send("GET", STATUS_PATH, Some(&once)).await.0, 401);
    // Thirty-one seconds either side of the host's clock.
    for (ts, nonce) in [(NOW_S - 31, 4), (NOW_S + 31, 5)] {
        let skewed = portal.sign("GET", STATUS_PATH, ts, nonce);
        assert_eq!(portal.send("GET", STATUS_PATH, Some(&skewed)).await.0, 401);
    }
    assert_eq!(
        control.refusals(),
        [
            "CONTROL refused cause=malformed",
            "CONTROL refused cause=bad_mac",
            "CONTROL refused cause=replayed",
            "CONTROL refused cause=skewed",
            "CONTROL refused cause=skewed",
        ]
    );
}

#[tokio::test]
async fn the_clock_decides_the_skew_and_a_moved_clock_moves_it() {
    let control = control(64).await;
    let late = control.portal.sign("GET", STATUS_PATH, NOW_S + 40, 1);
    assert_eq!(
        control.portal.send("GET", STATUS_PATH, Some(&late)).await.0,
        401
    );
    control.clock.advance_ms(40_000);
    let retried = control.portal.sign("GET", STATUS_PATH, NOW_S + 40, 2);
    assert_eq!(
        control
            .portal
            .send("GET", STATUS_PATH, Some(&retried))
            .await
            .0,
        200
    );
}

#[tokio::test]
async fn only_the_status_route_is_mounted_and_an_unmounted_one_looks_like_an_unauthenticated_one() {
    let control = control(64).await;
    let portal = &control.portal;
    // Behind a valid MAC: revoke (H3) and drain (L1) are not mounted yet, and a POST to status is
    // refused by method.
    let cases = [
        ("GET", "/control/revoke", 404),
        ("POST", "/control/revoke", 404),
        ("POST", "/control/drain", 404),
        ("GET", "/", 404),
        ("POST", STATUS_PATH, 405),
        ("DELETE", STATUS_PATH, 405),
    ];
    for (nonce, (method, path, expected)) in (10_u8..).zip(cases) {
        let authorization = portal.sign(method, path, NOW_S, nonce);
        assert_eq!(
            portal.send(method, path, Some(&authorization)).await.0,
            expected,
            "{method} {path}"
        );
    }
    // Without a MAC every address is the same 401, so a caller learns nothing of the routes.
    for path in ["/control/revoke", "/control/drain", "/nothing", STATUS_PATH] {
        assert_eq!(portal.send("GET", path, None).await.0, 401, "{path}");
    }
}

#[tokio::test]
async fn the_mac_covers_the_method_and_the_whole_target() {
    let control = control(64).await;
    let portal = &control.portal;
    let for_status = portal.sign("GET", STATUS_PATH, NOW_S, 1);
    // Another path.
    assert_eq!(
        portal
            .send("GET", "/control/revoke", Some(&for_status))
            .await
            .0,
        401
    );
    // The same path with a query nobody signed.
    let with_query = format!("{STATUS_PATH}?extra=1");
    let again = portal.sign("GET", STATUS_PATH, NOW_S, 2);
    assert_eq!(portal.send("GET", &with_query, Some(&again)).await.0, 401);
    // The same query, signed.
    let signed = portal.sign("GET", &with_query, NOW_S, 3);
    assert_eq!(portal.send("GET", &with_query, Some(&signed)).await.0, 200);
    // Another method.
    let get_signed = portal.sign("GET", STATUS_PATH, NOW_S, 4);
    assert_eq!(
        portal.send("POST", STATUS_PATH, Some(&get_signed)).await.0,
        401
    );
}

#[tokio::test]
async fn a_full_nonce_cache_refuses_until_the_skew_window_passes_on_the_monotonic_clock() {
    let control = control(1).await;
    let portal = &control.portal;
    assert_eq!(portal.status(NOW_S, 1).await.fault, None);
    let second = portal.sign("GET", STATUS_PATH, NOW_S, 2);
    assert_eq!(portal.send("GET", STATUS_PATH, Some(&second)).await.0, 503);
    // Thirty-one seconds later on both clocks the first nonce has left the cache.
    control.clock.advance_ms(31_000);
    control.monotonic.advance_ms(31_000);
    let third = portal.sign("GET", STATUS_PATH, NOW_S + 31, 3);
    assert_eq!(portal.send("GET", STATUS_PATH, Some(&third)).await.0, 200);
    assert_eq!(control.refusals(), ["CONTROL refused cause=cache_full"]);
}

#[tokio::test]
async fn the_mac_covers_the_body_the_request_carries() {
    let control = control(64).await;
    let portal = &control.portal;
    let body = b"{\"intent\":\"end\"}";
    // Signed for the body that is sent: authenticated (then refused by method, status takes a GET).
    let signed = portal.sign_body("POST", STATUS_PATH, body, NOW_S, 1);
    assert_eq!(
        portal
            .send_with_body("POST", STATUS_PATH, Some(&signed), body)
            .await
            .0,
        405
    );
    // Signed for another body, or for none: refused as a bad MAC.
    let other = portal.sign_body("POST", STATUS_PATH, b"{}", NOW_S, 2);
    assert_eq!(
        portal
            .send_with_body("POST", STATUS_PATH, Some(&other), body)
            .await
            .0,
        401
    );
    let bodiless = portal.sign("GET", STATUS_PATH, NOW_S, 3);
    assert_eq!(
        portal
            .send_with_body("GET", STATUS_PATH, Some(&bodiless), body)
            .await
            .0,
        401
    );
    assert_eq!(
        control.refusals(),
        [
            "CONTROL refused cause=bad_mac",
            "CONTROL refused cause=bad_mac"
        ]
    );
    // A body over the bound is refused without being judged.
    let big = vec![b'x'; df_table_host::control::MAXIMUM_CONTROL_BODY_BYTES + 1];
    let signed = portal.sign_body("POST", STATUS_PATH, &big, NOW_S, 4);
    assert_eq!(
        portal
            .send_with_body("POST", STATUS_PATH, Some(&signed), &big)
            .await
            .0,
        413
    );
}
