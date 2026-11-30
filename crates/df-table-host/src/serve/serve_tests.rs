//! How the production host's player listener ending decides the way serving ends: a listener
//! fault is never a clean stop, whichever of the fault and an interrupt is seen first, and a
//! listener that does not close after the cut is joined before the caller drains.

use std::io::ErrorKind;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::watch;

use super::{PlayerTasks, ServeError, StopWhenDropped, serve_players_only};
use crate::limits::{SHUTDOWN_CUT, SHUTDOWN_GRACE};

/// Sets its flag when dropped: the task that owns it has ended (or was aborted and dropped).
struct EndedFlag(Arc<AtomicBool>);

impl Drop for EndedFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Player tasks whose serving task is `serving` and whose watch never ends.
fn tasks(
    serving: impl std::future::Future<Output = std::io::Result<()>> + Send + 'static,
) -> PlayerTasks {
    (
        StopWhenDropped(tokio::spawn(serving)),
        StopWhenDropped(tokio::spawn(std::future::pending::<()>())),
    )
}

fn signals() -> (watch::Sender<bool>, watch::Sender<bool>) {
    (watch::channel(false).0, watch::channel(false).0)
}

#[tokio::test(start_paused = true)]
async fn a_listener_that_fails_while_serving_ends_serving_with_its_failure() {
    let (graceful, cut) = signals();
    let outcome = serve_players_only(
        tasks(async { Err(std::io::Error::from(ErrorKind::OutOfMemory)) }),
        &graceful,
        &cut,
        &|_: &str| {},
        &mut None,
        std::future::pending(),
    )
    .await;
    assert_eq!(outcome, Err(ServeError::Serving(ErrorKind::OutOfMemory)));
}

#[tokio::test(start_paused = true)]
async fn a_listener_fault_met_while_stopping_is_not_a_clean_stop() {
    let (graceful, cut) = signals();
    let mut asked = graceful.subscribe();
    // The listener fails just as the interrupt asks it to stop: the stop must not read as clean.
    let serving = async move {
        let _ = asked.wait_for(|set| *set).await;
        Err(std::io::Error::from(ErrorKind::OutOfMemory))
    };
    let outcome = serve_players_only(
        tasks(serving),
        &graceful,
        &cut,
        &|_: &str| {},
        &mut None,
        std::future::ready(Ok(())),
    )
    .await;
    assert_eq!(outcome, Err(ServeError::Serving(ErrorKind::OutOfMemory)));
}

#[tokio::test(start_paused = true)]
async fn a_listener_that_does_not_close_after_the_cut_is_joined_before_serving_returns() {
    let (graceful, cut) = signals();
    let ended = Arc::new(AtomicBool::new(false));
    let flag = EndedFlag(Arc::clone(&ended));
    let serving = async move {
        let _flag = flag;
        std::future::pending::<std::io::Result<()>>().await
    };
    let started = tokio::time::Instant::now();
    let outcome = serve_players_only(
        tasks(serving),
        &graceful,
        &cut,
        &|_: &str| {},
        &mut None,
        std::future::ready(Ok(())),
    )
    .await;
    assert_eq!(outcome, Err(ServeError::TeardownIncomplete));
    assert!(started.elapsed() >= SHUTDOWN_GRACE + SHUTDOWN_CUT);
    assert!(
        ended.load(Ordering::SeqCst),
        "the listener task was aborted and joined, not left to end after the drain"
    );
}

#[tokio::test(start_paused = true)]
async fn a_listener_that_closes_when_asked_is_a_clean_stop() {
    let (graceful, cut) = signals();
    let mut asked = graceful.subscribe();
    let serving = async move {
        let _ = asked.wait_for(|set| *set).await;
        Ok(())
    };
    let outcome = serve_players_only(
        tasks(serving),
        &graceful,
        &cut,
        &|_: &str| {},
        &mut None,
        std::future::ready(Ok(())),
    )
    .await;
    assert_eq!(outcome, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_control_listener_that_stops_stops_the_host_with_its_typed_exit() {
    let (graceful, graceful_seen) = watch::channel(false);
    let (cut, cut_seen) = watch::channel(false);
    let mut control = Some(StopWhenDropped(tokio::spawn(async { Ok(()) })));
    let outcome = serve_players_only(
        tasks(std::future::pending::<std::io::Result<()>>()),
        &graceful,
        &cut,
        &|_: &str| {},
        &mut control,
        std::future::pending(),
    )
    .await;
    assert_eq!(
        outcome,
        Err(ServeError::Placed(
            crate::descriptor::PlacedError::ControlLost
        ))
    );
    assert_eq!(outcome.expect_err("a stop").exit_code(), 68);
    assert!(control.is_none(), "the lost task was joined");
    // The players were told to stop at once.
    assert!(*graceful_seen.borrow() && *cut_seen.borrow());
}
