//! The two pieces every blocking file task of the host shares: running the work on the blocking
//! pool, and a write lock for the work that reads then writes one folder.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Runs blocking `work` on the blocking pool. A task that stopped without an answer (it panicked
/// or the runtime is stopping) is `stopped`.
pub(crate) async fn run_blocking<T, E>(
    work: impl FnOnce() -> Result<T, E> + Send + 'static,
    stopped: E,
) -> Result<T, E>
where
    T: Send + 'static,
    E: Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or(Err(stopped))
}

/// Runs `work`, a paid call, on a task of its own and waits for it. A request that is dropped (the
/// client left, or shutdown's grace ended) cannot cancel it, so an answer already paid for is
/// stored and recorded. A task that stopped without an answer is `stopped`.
pub(crate) async fn run_owned<T, E>(
    work: impl Future<Output = Result<T, E>> + Send + 'static,
    stopped: E,
) -> Result<T, E>
where
    T: Send + 'static,
    E: Send + 'static,
{
    tokio::spawn(work).await.unwrap_or(Err(stopped))
}

/// The work the host started on tasks of its own for requests (`run_tracked`), so shutdown can
/// wait for it: a request that is cut leaves its work running, and the host must not report that
/// it stopped, or drain its telemetry, while that work is still writing. At most `limit` tasks
/// run at once, and once shutdown has begun (`finish`) no new task is admitted.
#[derive(Debug)]
pub(crate) struct OwnedWork {
    state: Mutex<OwnedState>,
    limit: usize,
}

#[derive(Debug, Default)]
struct OwnedState {
    tasks: tokio::task::JoinSet<()>,
    closed: bool,
}

impl Default for OwnedWork {
    fn default() -> Self {
        Self::with_limit(crate::limits::MAXIMUM_OWNED_TASKS)
    }
}

/// Work that did not end by the shutdown deadline and was aborted: how many tasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unfinished(pub(crate) usize);

impl OwnedWork {
    /// A set that runs at most `limit` tasks at once.
    pub(crate) fn with_limit(limit: usize) -> Self {
        Self {
            state: Mutex::new(OwnedState::default()),
            limit,
        }
    }

    /// Starts `work` on a task this set tracks, and gives the answer when it ends. None when the
    /// set is full or shutdown has begun: the work was not started. The receiver reports an error
    /// when the task ended without an answer (it panicked or was aborted).
    fn spawn<T>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
    ) -> Option<tokio::sync::oneshot::Receiver<T>>
    where
        T: Send + 'static,
    {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        // Finished tasks are dropped as new ones start, so the set holds only what still runs.
        while state.tasks.try_join_next().is_some() {}
        if state.closed || state.tasks.len() >= self.limit {
            return None;
        }
        state.tasks.spawn(async move {
            // The request that waited for the answer may be gone: the work is done all the same.
            let _ = sender.send(work.await);
        });
        Some(receiver)
    }

    /// Stops admitting work, then waits up to `grace` for every tracked task to end. Those still
    /// running then are aborted and given `cut` to end, and counted in the error.
    pub(crate) async fn finish(
        &self,
        grace: std::time::Duration,
        cut: std::time::Duration,
    ) -> Result<(), Unfinished> {
        let mut tasks = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.closed = true;
            std::mem::take(&mut state.tasks)
        };
        async fn drain(tasks: &mut tokio::task::JoinSet<()>) {
            while tasks.join_next().await.is_some() {}
        }
        if tokio::time::timeout(grace, drain(&mut tasks)).await.is_ok() {
            return Ok(());
        }
        let unfinished = tasks.len();
        tasks.abort_all();
        // An aborted task ends at its next suspension; the wait only confirms it.
        let _ = tokio::time::timeout(cut, drain(&mut tasks)).await;
        Err(Unfinished(unfinished))
    }
}

/// `run_owned`, on a task `owned` tracks, so shutdown waits for the work (or aborts it and says
/// so) before the host reports that it stopped. Work the set did not admit (it is full, or the
/// host is stopping) never starts and is answered as `stopped`.
pub(crate) async fn run_tracked<T, E>(
    owned: &OwnedWork,
    work: impl Future<Output = Result<T, E>> + Send + 'static,
    stopped: E,
) -> Result<T, E>
where
    T: Send + 'static,
    E: Send + 'static,
{
    match owned.spawn(work) {
        Some(receiver) => receiver.await.unwrap_or(Err(stopped)),
        None => Err(stopped),
    }
}

/// A lock held around the work that reads then writes one folder of files, so one never overwrites
/// what another stored meanwhile. Taken only inside blocking work, never across an `.await`. A
/// panic of an earlier holder left no file half written (every write of the host is whole or not
/// at all), so a poisoned lock is still good.
pub(crate) struct WriteLock(Mutex<()>);

impl WriteLock {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(()))
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, ()> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
