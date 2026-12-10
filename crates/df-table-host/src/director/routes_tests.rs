//! The Director's routes against a host's playground, with no sleeping: the apply gate, a move
//! that fails to apply, a camera moved by something else, the host tick's own view of the stage,
//! and a hold that runs out on a paused clock.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use df_table::director::Request;
use df_table::director::reason::Reason;
use df_table::element::ElementId;
use df_table::inspect::InspectAudience;
use df_table::testkit::ManualClock;

use super::fixtures::{CAMERA_DEMO, camera_of, lines_starting, said, with_three_avatars};
use super::limits::HOST_TICK_MS;
use super::request::{ApplyCause, DirectorAct, DirectorError};
use super::routes::{DirectorRoutes, router_for, runtime_clock, tick_failed_line};
use super::workbench::Workbench;
use crate::test_support::{Running, STARTER_FILES, start};

/// The camera demo fixture with these elements on its stage, written inline.
fn inline_fixture(ids: &[&str]) -> String {
    let elements: Vec<String> = ids
        .iter()
        .map(|id| {
            format!(
                concat!(
                    r##"{{ "id": "{id}", "kind": "character", "label": "{id}", "##,
                    r##""x": 50, "y": 40, "color": "#d9a441", "shape": "circle", "##,
                    r##""width_units": 5, "height_units": 5 }}"##,
                ),
                id = id,
            )
        })
        .collect();
    CAMERA_DEMO.replace(
        r#""elements": "live""#,
        &format!(r#""elements": [{}]"#, elements.join(",")),
    )
}

async fn with_inline_stage(ids: &[&str]) -> Running {
    let running = start(&STARTER_FILES).await;
    running.write_asset("fixtures/camera_demo.json", &inline_fixture(ids));
    running
}

/// Routes of their own over a workbench whose clock only `director advance` moves.
fn manual_routes(running: &Running) -> Arc<DirectorRoutes> {
    Arc::new(DirectorRoutes::new(
        Arc::clone(&running.state),
        Workbench::new(InspectAudience::Operator, Arc::new(ManualClock::default())),
    ))
}

fn focus(element: &str, reason: Reason, hold_ms: Option<u64>) -> DirectorAct {
    DirectorAct::Focus {
        element: ElementId::new(element).expect("an element name"),
        reason: Some(reason),
        zoom_percent: None,
        over_ms: None,
        hold_ms,
    }
}

fn camera_target(running: &Running) -> Option<String> {
    running.state.playground().camera_target()
}

fn camera_serial(running: &Running) -> Option<u64> {
    running
        .state
        .playground()
        .snapshot()
        .scene
        .camera
        .set_value()
        .map(|camera| camera.serial)
}

fn logged(running: &Running) -> Vec<String> {
    running
        .state
        .log()
        .newest(10_000)
        .into_iter()
        .map(|line| line.text)
        .collect()
}

fn director_serial(routes: &DirectorRoutes) -> u64 {
    routes.with(|workbench| workbench.show().report.serial)
}

/// Lets every task that can run, run: a task blocked at the gate stays blocked.
async fn settle() {
    for _ in 0..20_000 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_tick_and_a_verb_cannot_apply_camera_moves_out_of_order() {
    let running = with_inline_stage(&["finn", "sigrun"]).await;
    let routes = manual_routes(&running);
    routes
        .act(focus("finn", Reason::Speaker, None))
        .await
        .expect("applies");
    routes
        .act(DirectorAct::Advance { by_ms: 1_000 })
        .await
        .expect("advances");
    // A request waits in the Director's inbox for the tick, which decides the focus on Sigrun and
    // is held just before it applies the move.
    routes.with(|workbench| {
        let view = workbench.view();
        let now = workbench.director_mut().now_ms();
        let request = Request::focus(Reason::Speaker, ElementId::new("sigrun").expect("a name"));
        workbench
            .director_mut()
            .request(now, &view, request)
            .expect("well formed");
    });
    routes.hook.hold_next.store(true, Ordering::SeqCst);
    let tick = tokio::spawn({
        let routes = Arc::clone(&routes);
        async move { routes.host_tick().await }
    });
    routes.hook.held.notified().await;
    assert_eq!(director_serial(&routes), 2, "the tick decided the focus");
    let verb = tokio::spawn({
        let routes = Arc::clone(&routes);
        async move { routes.act(DirectorAct::Wide { over_ms: None }).await }
    });
    settle().await;
    assert_eq!(
        director_serial(&routes),
        2,
        "the verb waits at the gate and has not decided"
    );
    routes.hook.release.notify_one();
    tick.await.expect("the tick ends");
    verb.await.expect("the verb ends").expect("applies");
    assert_eq!(director_serial(&routes), 3);
    assert_eq!(camera_target(&running), None, "the wide came last");
    assert_eq!(camera_serial(&running), Some(3));
    let lines = logged(&running);
    let position = |text: &str| lines.iter().position(|line| line.starts_with(text));
    assert!(
        position("CAMERA focus element=sigrun") < position("CAMERA wide reason=operator"),
        "{lines:?}"
    );
}

#[tokio::test]
async fn a_pull_back_that_failed_to_apply_is_made_again_and_the_camera_ends_wide() {
    let running = with_inline_stage(&["finn", "sigrun"]).await;
    let routes = manual_routes(&running);
    routes
        .act(focus("finn", Reason::Reveal, Some(1_000)))
        .await
        .expect("applies");
    assert_eq!(camera_target(&running).as_deref(), Some("finn"));
    routes.hook.fail_next.store(1, Ordering::SeqCst);
    let reply = routes
        .act(DirectorAct::Advance { by_ms: 1_000 })
        .await
        .expect("the verb is accepted");
    assert_eq!(reply.problems.len(), 1, "{reply:?}");
    assert_eq!(
        camera_target(&running).as_deref(),
        Some("finn"),
        "the move did not reach the screen"
    );
    routes.host_tick().await;
    assert_eq!(camera_target(&running), None);
    let lines = logged(&running);
    let count = |text: &str| lines.iter().filter(|line| line.contains(text)).count();
    assert_eq!(
        count("CAMERA apply_failed kind=wide target=- error=fixture_changed"),
        1,
        "the failure is a typed key, never a status number: {lines:?}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.starts_with("CAMERA") && line.contains("status=")),
        "{lines:?}"
    );
    assert_eq!(count("CAMERA wide reason=timeout serial=2"), 1, "{lines:?}");
    assert_eq!(count("CAMERA wide reason=timeout serial=3"), 1, "{lines:?}");
}

#[tokio::test]
async fn a_focus_whose_element_left_the_fixture_before_it_applied_is_forgotten() {
    let running = with_inline_stage(&["finn", "sigrun"]).await;
    let routes = manual_routes(&running);
    routes.hook.hold_next.store(true, Ordering::SeqCst);
    let first = tokio::spawn({
        let routes = Arc::clone(&routes);
        async move { routes.act(focus("finn", Reason::Speaker, None)).await }
    });
    routes.hook.held.notified().await;
    running.write_asset("fixtures/camera_demo.json", &inline_fixture(&["sigrun"]));
    routes.hook.release.notify_one();
    let reply = first.await.expect("ends").expect("the verb is accepted");
    assert!(
        reply
            .problems
            .iter()
            .any(|problem| problem.contains("no element 'finn'")),
        "{reply:?}"
    );
    assert_eq!(camera_target(&running), None);
    let held = routes.with(|workbench| workbench.show().report.active);
    assert_eq!(
        held, None,
        "the Director does not hold what was never shown"
    );
    // Finn comes back; the same request is a move, not already_focused.
    running.write_asset(
        "fixtures/camera_demo.json",
        &inline_fixture(&["finn", "sigrun"]),
    );
    routes
        .act(DirectorAct::Advance { by_ms: 1_000 })
        .await
        .expect("advances");
    let reply = routes
        .act(focus("finn", Reason::Speaker, None))
        .await
        .expect("applies");
    assert!(reply.problems.is_empty(), "{reply:?}");
    assert_eq!(camera_target(&running).as_deref(), Some("finn"));
    assert!(
        !logged(&running)
            .iter()
            .any(|line| line.contains("already_focused"))
    );
}

#[tokio::test]
async fn the_host_tick_pulls_back_from_an_element_removed_from_the_fixture() {
    let running = with_inline_stage(&["finn", "sigrun"]).await;
    let routes = manual_routes(&running);
    routes
        .act(focus("finn", Reason::Speaker, None))
        .await
        .expect("applies");
    running.write_asset("fixtures/camera_demo.json", &inline_fixture(&["sigrun"]));
    routes.host_tick().await;
    assert_eq!(camera_target(&running), None);
    assert!(
        logged(&running)
            .iter()
            .any(|line| line.starts_with("CAMERA wide reason=target_gone")),
        "{:?}",
        logged(&running)
    );
}

#[tokio::test]
async fn a_scene_camera_reset_is_seen_so_the_next_focus_on_the_same_element_moves() {
    let running = with_three_avatars().await;
    said(&running, "camera focus finn reason=speaker").await;
    said(&running, "scene camera-reset").await;
    assert_eq!(camera_of(&running).await.expect("a camera").target, None);
    said(&running, "director advance 1000").await;
    let answer = said(&running, "camera focus finn reason=speaker").await;
    assert!(!answer.contains("already_focused"), "{answer}");
    assert_eq!(
        lines_starting(&running, "CAMERA focus").await.len(),
        2,
        "a new CAMERA focus line"
    );
    assert_eq!(
        camera_of(&running)
            .await
            .expect("a camera")
            .target
            .as_deref(),
        Some("finn")
    );
    assert_eq!(
        lines_starting(&running, "CAMERA released reason=moved_elsewhere")
            .await
            .len(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn the_host_tick_returns_the_camera_when_its_hold_ends_with_nobody_asking() {
    let running = with_inline_stage(&["finn"]).await;
    let routes = Arc::new(DirectorRoutes::new(
        Arc::clone(&running.state),
        Workbench::new(InspectAudience::Operator, runtime_clock()),
    ));
    routes
        .act(focus("finn", Reason::Reveal, Some(5_000)))
        .await
        .expect("applies");
    assert_eq!(camera_target(&running).as_deref(), Some("finn"));
    tokio::time::advance(Duration::from_millis(5_000 + HOST_TICK_MS)).await;
    routes.host_tick().await;
    assert_eq!(camera_target(&running), None);
    let wide: Vec<String> = logged(&running)
        .into_iter()
        .filter(|line| line.starts_with("CAMERA wide"))
        .collect();
    assert_eq!(wide, ["CAMERA wide reason=timeout serial=2 over=1200"]);
}

#[tokio::test]
async fn every_move_the_playground_applies_writes_what_it_drew_and_how_long_it_took() {
    let running = with_inline_stage(&["finn"]).await;
    let routes = manual_routes(&running);
    routes
        .act(DirectorAct::Focus {
            element: ElementId::new("finn").expect("an element name"),
            reason: Some(Reason::Reveal),
            zoom_percent: Some(150),
            over_ms: None,
            hold_ms: Some(1_000),
        })
        .await
        .expect("applies");
    routes
        .act(DirectorAct::Advance { by_ms: 1_000 })
        .await
        .expect("advances");
    let applied: Vec<String> = logged(&running)
        .into_iter()
        .filter(|line| line.starts_with("CAMERA applied"))
        .collect();
    assert_eq!(applied.len(), 2, "{applied:?}");
    let without_duration = |line: &str| {
        let (head, duration) = line.rsplit_once(" duration_ms=").expect("a duration");
        assert!(duration.parse::<u64>().is_ok(), "{line}");
        head.to_owned()
    };
    assert_eq!(
        without_duration(&applied[0]),
        "CAMERA applied kind=focus target=finn zoom=150 over_ms=1500"
    );
    assert_eq!(
        without_duration(&applied[1]),
        "CAMERA applied kind=wide target=- zoom=100 over_ms=1200"
    );
}

#[test]
fn a_refused_tick_writes_the_error_s_key_and_no_sentence() {
    let error = DirectorError::InvalidAdvance { by_ms: 7 };
    assert_eq!(
        tick_failed_line(&error),
        "CAMERA tick_failed error=invalid_advance"
    );
}

#[test]
fn every_apply_cause_key_is_its_serde_name() {
    for cause in ApplyCause::ALL {
        assert_eq!(
            serde_json::to_value(cause).expect("serializes"),
            serde_json::json!(cause.key())
        );
        assert_eq!(ApplyCause::from_key(cause.key()), Some(cause));
    }
}

#[tokio::test(start_paused = true)]
async fn the_host_tick_says_when_it_starts_and_when_it_stops() {
    let running = start(&STARTER_FILES).await;
    // The server builds its router in its own task: one answer means the router is built.
    crate::client::get(running.port, crate::wire::route::EVENTS)
        .await
        .expect("the host answers");
    let count = |text: &str| {
        logged(&running)
            .iter()
            .filter(|line| line.as_str() == text)
            .count()
    };
    let started = format!("DIRECTOR tick_started interval_ms={HOST_TICK_MS}");
    let before = count(&started);
    assert_eq!(before, 1, "the host's own Director started its tick");
    let router = router_for(Arc::clone(&running.state), InspectAudience::Operator);
    assert_eq!(count(&started), before + 1);
    drop(router);
    tokio::time::sleep(Duration::from_millis(HOST_TICK_MS * 2)).await;
    assert_eq!(
        count("DIRECTOR tick_stopped"),
        1,
        "only the dropped routes' tick stopped"
    );
}
