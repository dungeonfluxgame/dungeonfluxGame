use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::sync::Notify;

use crate::blocking::{OwnedWork, Unfinished, run_owned, run_tracked};

#[tokio::test]
async fn owned_work_finishes_after_the_request_that_waited_for_it_is_dropped() {
    let gate = Arc::new(Notify::new());
    let finished = Arc::new(AtomicBool::new(false));
    let work = {
        let (gate, finished) = (Arc::clone(&gate), Arc::clone(&finished));
        async move {
            gate.notified().await;
            finished.store(true, Ordering::SeqCst);
            Ok::<_, &'static str>(7)
        }
    };
    // The client leaves: the request future is dropped while the work is still waiting.
    let waited = tokio::time::timeout(Duration::from_millis(20), run_owned(work, "stopped")).await;
    assert!(
        waited.is_err(),
        "the request was still waiting when it was dropped"
    );
    assert!(!finished.load(Ordering::SeqCst));
    gate.notify_one();
    for _ in 0..100 {
        if finished.load(Ordering::SeqCst) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the owned work was cancelled with its request");
}

#[tokio::test]
async fn owned_work_that_panics_is_reported_as_stopped() {
    let result = run_owned(
        async { panic!("the work failed") as Result<u8, &'static str> },
        "stopped",
    )
    .await;
    assert_eq!(result, Err("stopped"));
}

#[tokio::test(start_paused = true)]
async fn tracked_work_that_outlives_its_request_is_waited_for_by_the_shutdown() {
    let owned = Arc::new(OwnedWork::default());
    let finished = Arc::new(AtomicBool::new(false));
    let work = {
        let finished = Arc::clone(&finished);
        async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            finished.store(true, Ordering::SeqCst);
            Ok::<_, &'static str>(1)
        }
    };
    // The request is cut while the work runs; the clock is controlled, so it is still running.
    let request = tokio::spawn({
        let owned = Arc::clone(&owned);
        async move { run_tracked(&owned, work, "stopped").await }
    });
    tokio::task::yield_now().await;
    request.abort();
    assert!(!finished.load(Ordering::SeqCst));

    let shutdown = owned
        .finish(Duration::from_secs(5), Duration::from_secs(1))
        .await;

    assert_eq!(shutdown, Ok(()));
    assert!(
        finished.load(Ordering::SeqCst),
        "the work ended before the stop"
    );
}

#[tokio::test(start_paused = true)]
async fn tracked_work_that_does_not_end_by_the_deadline_is_aborted_and_counted() {
    let owned = Arc::new(OwnedWork::default());
    let waiting = tokio::spawn({
        let owned = Arc::clone(&owned);
        async move {
            run_tracked(
                &owned,
                std::future::pending::<Result<(), &'static str>>(),
                "stopped",
            )
            .await
        }
    });
    tokio::task::yield_now().await;

    let shutdown = owned
        .finish(Duration::from_secs(5), Duration::from_secs(1))
        .await;

    assert_eq!(shutdown, Err(Unfinished(1)));
    assert_eq!(waiting.await.expect("the request ends"), Err("stopped"));
}

#[tokio::test]
async fn work_past_the_admission_bound_is_refused_not_queued() {
    let owned = Arc::new(OwnedWork::with_limit(1));
    let gate = Arc::new(Notify::new());
    let first = tokio::spawn({
        let (owned, gate) = (Arc::clone(&owned), Arc::clone(&gate));
        async move {
            run_tracked(
                &owned,
                async move {
                    gate.notified().await;
                    Ok::<_, &'static str>(1)
                },
                "stopped",
            )
            .await
        }
    });
    tokio::task::yield_now().await;
    let second = run_tracked(&owned, async { Ok::<_, &'static str>(2) }, "stopped").await;
    assert_eq!(second, Err("stopped"), "the second task was not admitted");
    gate.notify_one();
    assert_eq!(first.await.expect("the request ends"), Ok(1));
    // Room again once the first ended.
    assert_eq!(
        run_tracked(&owned, async { Ok::<_, &'static str>(3) }, "stopped").await,
        Ok(3)
    );
}

#[tokio::test]
async fn once_shutdown_has_begun_no_work_is_admitted() {
    let owned = OwnedWork::default();
    owned
        .finish(Duration::from_secs(1), Duration::from_secs(1))
        .await
        .expect("nothing was running");
    let started = Arc::new(AtomicBool::new(false));
    let late = {
        let started = Arc::clone(&started);
        async move {
            started.store(true, Ordering::SeqCst);
            Ok::<_, &'static str>(1)
        }
    };
    assert_eq!(run_tracked(&owned, late, "stopped").await, Err("stopped"));
    assert!(!started.load(Ordering::SeqCst), "the late work never ran");
}
