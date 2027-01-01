//! The picture generator: it starts a job, awaits the backend under a named deadline, checks the
//! bytes, stores the picture through the media library's staged upload and records the request and
//! the outcome.
//!
//! The host owns the `.await`: each job runs on its own task whose handle is kept in its record
//! alongside its state for `media generate status`. Dropping a caller's waiter stops only waiting;
//! calling `ImageGenerator::cancel` aborts the job's task directly so the in-flight backend future
//! drops immediately (terminating child processes such as `codex-cli`), releases its spend
//! reservation without committing, and skips storage. Nothing here limits how many pictures are
//! made or what they cost: the ledger of this feature is the audit line, which records and never
//! blocks.
//!
//! The picture is stored as the backend delivered it. The workspace's WebP encoder lives behind
//! the image service and is not reachable from the host, so a Codex PNG stays a PNG (an accepted
//! media type), and the provenance says so.

use std::path::PathBuf;
use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError, RwLock, Weak,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use df_imagery::sheet_view::{SheetView, sheet_view};
use df_table::ports::Clock;
use df_types::saturating_millis;

use super::backend::{BackendError, BackendLimits, ImageBackend, backend_from_environment};
use super::events::ImageGenEvent;
use super::limits::{
    DEFAULT_DEADLINE, DEFAULT_GRACE, DEFAULT_REFERENCE_CAP, MAXIMUM_REMEMBERED_JOBS,
    PROVENANCE_SUFFIX,
};
use super::model::{BackendRequest, GeneratedImage, ImageRequest, Priority, SheetPick};
use super::request::{
    BackendView, GenerateError, JobState, JobView, PictureCause, Provenance, Sidecar,
};
use crate::io_cause::IoCause;
use crate::media_library::{media_directory, store_bytes};
use crate::state::AppState;

/// How far the shape of a delivered picture may be from the asked one, in percent: a backend
/// rounds its sides to a step of its own.
const SHAPE_TOLERANCE_PERCENT: u64 = 3;

/// The width and height asked of `backend` for `request`: a size the backend was switched to
/// replaces the shape's own.
fn asked_size(request: &ImageRequest, backend: &dyn ImageBackend) -> (u32, u32) {
    backend.tuning().size.map_or_else(
        || request.aspect().requested_size(),
        |size| (size.width_px(), size.height_px()),
    )
}

/// Whether a picture of `delivered` sides has the shape of `asked` (within
/// `SHAPE_TOLERANCE_PERCENT`), so nothing was padded or stretched to fit.
pub(super) fn shape_kept(asked: (u32, u32), delivered: (u32, u32)) -> bool {
    let across = u64::from(asked.0) * u64::from(delivered.1);
    let down = u64::from(delivered.0) * u64::from(asked.1);
    across.abs_diff(down) * 100 <= across.max(down) * SHAPE_TOLERANCE_PERCENT
}

/// The variable that sets the deadline of each generation, in whole seconds above zero.
pub const DEADLINE_SECONDS_VARIABLE: &str = "DF_IMAGEGEN_DEADLINE_SECS";
/// The variable naming a folder for each stored picture's provenance sidecar.
pub const PROVENANCE_DIRECTORY_VARIABLE: &str = "DF_IMAGEGEN_PROVENANCE_DIR";

/// A deadline setting that is not a whole number of seconds above zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadlineSettingError {
    pub text: String,
}

impl std::fmt::Display for DeadlineSettingError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "the deadline '{}' is not a whole number of seconds above zero",
            self.text
        )
    }
}

impl std::error::Error for DeadlineSettingError {}

/// The deadline a setting's text asks for; no text is `DEFAULT_DEADLINE`.
pub fn deadline_setting(text: Option<&str>) -> Result<Duration, DeadlineSettingError> {
    let Some(text) = text else {
        return Ok(DEFAULT_DEADLINE);
    };
    text.parse::<u64>()
        .ok()
        .filter(|seconds| *seconds > 0)
        .map(Duration::from_secs)
        .ok_or_else(|| DeadlineSettingError {
            text: text.to_owned(),
        })
}

/// The deadline the setting's text asks for or, when it does not read, `DEFAULT_DEADLINE` with
/// an audit line that names the setting.
pub(super) fn deadline_or_default(app: &AppState, text: Option<&str>) -> Duration {
    deadline_setting(text).unwrap_or_else(|_| {
        app.record_line_and_echo(
            ImageGenEvent::InvalidSetting {
                variable: DEADLINE_SECONDS_VARIABLE,
                default: DEFAULT_DEADLINE,
            }
            .line(),
        );
        DEFAULT_DEADLINE
    })
}

/// Monotonic time since the generator was made: the default clock, read only here at the edge.
struct MonotonicClock {
    origin: Instant,
}

impl Clock for MonotonicClock {
    fn now_ms(&self) -> u64 {
        saturating_millis(self.origin.elapsed())
    }
}

/// The job's end as its waiter receives it: its stored picture or the reason it has none. The
/// sender is gone without an answer when the job's task stopped (it panicked or the runtime is
/// stopping).
pub type JobEnd = oneshot::Receiver<Result<JobView, GenerateError>>;

/// A started job: how it stands now and the receiver of its end. Dropping `finished` stops only the
/// waiting; the job goes on and its record keeps its task.
pub struct Started {
    pub view: JobView,
    pub finished: JobEnd,
}

struct JobRecord {
    job: u64,
    name: String,
    backend: &'static str,
    deadline: Duration,
    started_ms: u64,
    /// Set when the job ended.
    elapsed_ms: Option<u64>,
    state: JobState,
    /// The job's task, kept by its owner until the job ends or is cancelled.
    task: Option<JoinHandle<()>>,
    /// Weak handle to the host audit log so `cancel(job_id)` can record without creating an `Arc`
    /// cycle with `AppState`.
    app: Option<Weak<AppState>>,
}

impl JobRecord {
    fn view(&self, now_ms: u64) -> JobView {
        JobView {
            job: self.job,
            name: self.name.clone(),
            deadline_ms: saturating_millis(self.deadline),
            elapsed_ms: self
                .elapsed_ms
                .unwrap_or_else(|| now_ms.saturating_sub(self.started_ms)),
            state: self.state.clone(),
        }
    }

    fn is_running(&self) -> bool {
        self.state == JobState::Running
    }
}

/// Drops the oldest items that are not `running` until fewer than `maximum` are left, so one more
/// fits. Running items are kept even past `maximum`.
pub(super) fn forget_oldest_finished<T>(
    items: &mut Vec<T>,
    maximum: usize,
    running: impl Fn(&T) -> bool,
) {
    while items.len() >= maximum {
        let Some(oldest) = items.iter().position(|item| !running(item)) else {
            return;
        };
        items.remove(oldest);
    }
}

/// The generator: its backend, the deadline each job gets and the jobs so far. The backend can be
/// switched while the host runs (`switch_backend`): a job keeps the backend it started on, and the
/// lock is held only to read or replace it, never across an await.
pub struct ImageGenerator {
    backend: RwLock<Arc<dyn ImageBackend>>,
    deadline: Duration,
    grace: Duration,
    provenance_directory: Option<PathBuf>,
    clock: Arc<dyn Clock>,
    jobs: Mutex<Vec<JobRecord>>,
    next_job: AtomicU64,
    /// The soft cap on the pictures a plate request the host builds itself carries.
    reference_cap: AtomicUsize,
}

impl ImageGenerator {
    pub fn new(backend: Arc<dyn ImageBackend>) -> Self {
        Self {
            backend: RwLock::new(backend),
            deadline: DEFAULT_DEADLINE,
            grace: DEFAULT_GRACE,
            provenance_directory: None,
            clock: Arc::new(MonotonicClock {
                origin: Instant::now(),
            }),
            jobs: Mutex::new(Vec::new()),
            next_job: AtomicU64::new(1),
            reference_cap: AtomicUsize::new(DEFAULT_REFERENCE_CAP),
        }
    }

    /// The generator this process's environment asks for. A deadline setting that does not read
    /// is named in an audit line and the default deadline is used.
    pub fn from_environment(app: &AppState) -> Self {
        let text = crate::environment::text(DEADLINE_SECONDS_VARIABLE);
        let deadline = deadline_or_default(app, text.as_deref());
        let mut generator =
            Self::new(Arc::from(backend_from_environment())).with_deadline(deadline);
        if let Some(directory) = crate::environment::path(PROVENANCE_DIRECTORY_VARIABLE) {
            generator = generator.with_provenance_directory(directory);
        }
        generator
    }

    pub fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    pub fn with_grace(mut self, grace: Duration) -> Self {
        self.grace = grace;
        self
    }

    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// Writes `<name>.provenance.json` into `directory` after each stored picture.
    pub fn with_provenance_directory(mut self, directory: PathBuf) -> Self {
        self.provenance_directory = Some(directory);
        self
    }

    pub fn deadline(&self) -> Duration {
        self.deadline
    }

    /// The backend new jobs start on.
    fn backend(&self) -> Arc<dyn ImageBackend> {
        Arc::clone(&self.backend.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Whether the backend new jobs start on makes pictures at all.
    pub fn generates(&self) -> bool {
        self.backend().generates()
    }

    /// The backend's name, as provenance and audit lines show it.
    pub fn backend_name(&self) -> &'static str {
        self.backend().name()
    }

    /// What the backend takes, with the pictures held to the soft cap (`reference_cap`): the
    /// callers that build a plate request fit its pictures to this, so a request carries few
    /// references even where the backend takes more. A request handed to the service is checked
    /// against the backend's own maximum, not the cap.
    pub fn backend_limits(&self) -> BackendLimits {
        self.capped(self.backend().limits())
    }

    /// The soft cap on the pictures of a plate request the host builds itself.
    pub fn reference_cap(&self) -> usize {
        self.reference_cap.load(Ordering::Relaxed)
    }

    /// Sets the soft cap, and records it with the backend's own maximum beside it.
    pub fn set_reference_cap(&self, app: &AppState, maximum: usize) -> BackendView {
        self.reference_cap.store(maximum, Ordering::Relaxed);
        app.record_line(
            ImageGenEvent::ReferenceCap {
                maximum: maximum.min(self.backend().limits().maximum_pictures),
                backend_maximum: self.backend().limits().maximum_pictures,
            }
            .line(),
        );
        self.backend_view()
    }

    /// `limits` with the pictures held to the soft cap, never above the backend's own maximum.
    fn capped(&self, mut limits: BackendLimits) -> BackendLimits {
        limits.maximum_pictures = limits.maximum_pictures.min(self.reference_cap());
        limits
    }

    /// The backend new jobs start on, what it takes and how many jobs are running.
    pub fn backend_view(&self) -> BackendView {
        let backend = self.backend();
        let tuning = backend.tuning();
        BackendView {
            backend: backend.name().to_owned(),
            limits: self.capped(backend.limits()),
            running: u64::try_from(self.running()).unwrap_or(u64::MAX),
            size: tuning.size,
            steps: tuning.steps,
            reference_cap: self.reference_cap(),
        }
    }

    /// Makes `backend` the one new jobs start on, once its preconditions hold (looked at on the
    /// blocking pool); one that does not hold is refused with its reason and nothing changes. The
    /// jobs running go on with the backend they started on. Records one `IMAGEGEN switched` line.
    pub async fn switch_backend(
        &self,
        app: &AppState,
        backend: Arc<dyn ImageBackend>,
    ) -> Result<BackendView, GenerateError> {
        let candidate = Arc::clone(&backend);
        tokio::task::spawn_blocking(move || candidate.check())
            .await
            .map_err(|_| GenerateError::Stopped { job: None })?
            .map_err(|backend| GenerateError::Backend { job: None, backend })?;
        let to = backend.name();
        let view_tuning = backend.tuning();
        let from = {
            let mut slot = self.backend.write().unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *slot, backend).name()
        };
        let view = self.backend_view();
        app.record_line_and_echo(
            ImageGenEvent::Switched {
                from,
                to,
                tuning: view_tuning,
                running: self.running(),
            }
            .line(),
        );
        Ok(view)
    }

    fn jobs(&self) -> MutexGuard<'_, Vec<JobRecord>> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether stored pictures get a provenance sidecar.
    pub fn provenance_directory_set(&self) -> bool {
        self.provenance_directory.is_some()
    }

    /// Whether the backend runs with a Codex home (its path is never shown).
    pub fn codex_home_set(&self) -> bool {
        self.backend().codex_home_set()
    }

    /// How many jobs are running now.
    pub fn running(&self) -> usize {
        self.jobs()
            .iter()
            .filter(|record| record.is_running())
            .count()
    }

    /// Whether a job with the exact media name `name` is currently running.
    pub fn is_job_running(&self, name: &str) -> bool {
        self.jobs()
            .iter()
            .any(|record| record.name == name && record.is_running())
    }

    /// Aborts a running or queued job so its backend future drops immediately (terminating any
    /// child process such as `codex-cli`), releases its spend reservation without committing or
    /// storing to disk, decrements the running count, and records `IMAGEGEN cancelled`. Returns
    /// `false` if the job already finished or does not exist.
    pub fn cancel(&self, job_id: u64) -> bool {
        let now_ms = self.clock.now_ms();
        let (task, app, name, backend, elapsed_ms) = {
            let mut jobs = self.jobs();
            let Some(record) = jobs.iter_mut().find(|record| record.job == job_id) else {
                return false;
            };
            if !record.is_running() {
                return false;
            }
            let elapsed_ms = now_ms.saturating_sub(record.started_ms);
            record.elapsed_ms = Some(elapsed_ms);
            record.state = JobState::Failed {
                error: GenerateError::Stopped { job: Some(job_id) },
                message: "the generation was cancelled".to_owned(),
            };
            (
                record.task.take(),
                record.app.take(),
                record.name.clone(),
                record.backend,
                elapsed_ms,
            )
        };
        if let Some(task) = task {
            task.abort();
        }
        if let Some(app) = app.and_then(|weak| weak.upgrade()) {
            app.record_line_and_echo(
                ImageGenEvent::Cancelled {
                    job: job_id,
                    name,
                    duration: Duration::from_millis(elapsed_ms),
                    backend,
                }
                .line(),
            );
        }
        true
    }

    fn is_job_id_running(&self, job: u64) -> bool {
        self.jobs()
            .iter()
            .any(|record| record.job == job && record.is_running())
    }

    /// How the job that ended last ended: `stored`, or its error's key. `None` before any ended.
    pub fn last_outcome(&self) -> Option<&'static str> {
        let jobs = self.jobs();
        let ended = jobs
            .iter()
            .filter_map(|record| {
                let elapsed_ms = record.elapsed_ms?;
                Some((
                    record.started_ms.saturating_add(elapsed_ms),
                    record.job,
                    record,
                ))
            })
            .max_by_key(|(ended_ms, job, _)| (*ended_ms, *job))?;
        match &ended.2.state {
            JobState::Stored { .. } => Some("stored"),
            JobState::Failed { error, .. } => Some(error.key()),
            JobState::Running => None,
        }
    }

    /// Every job remembered, oldest first.
    pub fn views(&self) -> Vec<JobView> {
        let now_ms = self.clock.now_ms();
        self.jobs()
            .iter()
            .map(|record| record.view(now_ms))
            .collect()
    }

    /// Checks the preconditions, then starts the job. A refusal here is typed and nothing ran;
    /// the caller records it.
    pub async fn start(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        request: ImageRequest,
    ) -> Result<Started, GenerateError> {
        let asked_ms = self.clock.now_ms();
        // The job keeps this backend to its end, whatever it is switched to meanwhile.
        let backend = self.backend();
        self.check(app, &backend, asked_ms).await?;
        // The pictures and the text are held to the bounds of the backend that sends them, not
        // only to the request's own, so a request the backend cannot take opens no job.
        let limits = backend.limits();
        request.check_pictures(limits.maximum_pictures)?;
        limits
            .check_text(&request.sent_text(&limits))
            .and_then(|()| match request.negative_text(&limits) {
                Some(negative) => limits.check_negative(&negative),
                None => Ok(()),
            })
            .map_err(|backend| GenerateError::Backend { job: None, backend })?;
        let (width_px, height_px) = asked_size(&request, backend.as_ref());
        let estimated_supplier =
            df_commerce::margin::image_supplier_micro_usd(backend.name(), width_px, height_px);
        // Reserve pool capacity atomically inside the job's spawned task so the RAII hold stays
        // active across the entire async generation call and releases on completion, failure, or
        // cancellation. Wait for admission before opening a job record.
        let (admit_tx, admit_rx) = oneshot::channel();
        let (go_tx, go_rx) = oneshot::channel::<(
            u64,
            ImageRequest,
            oneshot::Sender<Result<JobView, GenerateError>>,
        )>();
        let generator = Arc::clone(self);
        let task_app = Arc::clone(app);
        let task_backend = Arc::clone(&backend);
        let task = tokio::spawn(async move {
            let reservation = match task_app.spend().reserve_pool(estimated_supplier) {
                Ok(reservation) => {
                    let _ = admit_tx.send(Ok(()));
                    reservation
                }
                Err(refusal) => {
                    let _ = admit_tx.send(Err(refusal));
                    return;
                }
            };
            let Ok((job, request, end)) = go_rx.await else {
                // `open_job` failed or caller dropped; `reservation` drops here and releases.
                return;
            };
            let wait_ms = generator.clock.now_ms().saturating_sub(asked_ms);
            task_app.record_line_and_echo(
                ImageGenEvent::Started {
                    job,
                    wait: Duration::from_millis(wait_ms),
                }
                .line(),
            );
            let outcome = generator
                .run(
                    &task_app,
                    job,
                    request,
                    task_backend.as_ref(),
                    reservation,
                    estimated_supplier,
                )
                .await;
            // A waiter that went away stopped only waiting; the record holds the job's end.
            let _ = end.send(outcome);
        });
        match admit_rx.await {
            Ok(Ok(())) => {}
            Ok(Err(refusal)) => {
                app.record_line_and_echo(format!(
                    "SPEND refused kind=image backend={} reason={refusal:?}",
                    backend.name()
                ));
                let backend = match refusal {
                    crate::spend::SpendRefusal::InsufficientPool {
                        balance_micro_usd,
                        required_micro_usd,
                    } => {
                        crate::narrative::story_spine::set_pool_empty_badge(app, true);
                        BackendError::InsufficientPool {
                            balance_micro_usd,
                            required_micro_usd,
                        }
                    }
                    crate::spend::SpendRefusal::InvalidMargin(_) => BackendError::Unaccepted {
                        detail: refusal.to_string(),
                    },
                };
                return Err(GenerateError::Backend { job: None, backend });
            }
            Err(_) => return Err(GenerateError::Stopped { job: None }),
        }
        let (view, running) = match self.open_job(request.name(), app, backend.name()) {
            Ok(opened) => opened,
            Err(error) => {
                drop(go_tx);
                let _ = task.await;
                return Err(error);
            }
        };
        app.record_line(
            ImageGenEvent::Requested {
                job: view.job,
                name: request.name().to_owned(),
                purpose: request.purpose(),
                aspect: request.aspect(),
                size: asked_size(&request, backend.as_ref()),
                prompt_chars: request.prompt().chars().count(),
                deadline: self.deadline,
                backend: backend.name(),
                running,
            }
            .line(),
        );
        if request.priority() != Priority::Normal {
            app.record_line(
                ImageGenEvent::Prioritised {
                    job: view.job,
                    name: request.name().to_owned(),
                    priority: request.priority(),
                    backend: backend.name(),
                }
                .line(),
            );
        }
        let attached: Vec<String> = request
            .references()
            .iter()
            .cloned()
            .chain(request.things().iter().map(|thing| thing.picture.clone()))
            .collect();
        if request.base().is_some() || !attached.is_empty() || !request.left_out().is_empty() {
            app.record_line(
                ImageGenEvent::References {
                    job: view.job,
                    name: request.name().to_owned(),
                    base: request.base().map(str::to_owned),
                    attached,
                    maximum: self.capped(limits).maximum_pictures,
                    backend_maximum: limits.maximum_pictures,
                    left_out: request.left_out().to_vec(),
                }
                .line(),
            );
        }
        let job = view.job;
        let (end, finished) = oneshot::channel();
        if self.attach_task(job, task) {
            let _ = go_tx.send((job, request, end));
        }
        Ok(Started { view, finished })
    }

    /// Looks at the backend's preconditions on the blocking pool and records how long that took
    /// and what it found. A check task that stopped without an answer found nothing to record.
    async fn check(
        &self,
        app: &AppState,
        backend: &Arc<dyn ImageBackend>,
        asked_ms: u64,
    ) -> Result<(), GenerateError> {
        let checking = Arc::clone(backend);
        let checked = tokio::task::spawn_blocking(move || checking.check())
            .await
            .map_err(|_| GenerateError::Stopped { job: None })?;
        let checked_ms = self.clock.now_ms().saturating_sub(asked_ms);
        app.record_line(
            ImageGenEvent::Check {
                backend: backend.name(),
                duration: Duration::from_millis(checked_ms),
                failed: checked.as_ref().err().cloned(),
            }
            .line(),
        );
        checked.map_err(|backend| GenerateError::Backend { job: None, backend })
    }

    /// Hands the job's task to its record if the job is still running, or aborts the task
    /// immediately if the job was cancelled before the handle was attached.
    fn attach_task(&self, job: u64, task: JoinHandle<()>) -> bool {
        let mut jobs = self.jobs();
        if let Some(record) = jobs
            .iter_mut()
            .find(|record| record.job == job && record.is_running())
        {
            record.task = Some(task);
            return true;
        }
        drop(jobs);
        task.abort();
        false
    }

    /// Adds a running job named `name`, unless one of that name is running. Gives its view and how
    /// many jobs are running now, this one included.
    fn open_job(
        &self,
        name: &str,
        app: &Arc<AppState>,
        backend: &'static str,
    ) -> Result<(JobView, usize), GenerateError> {
        let mut jobs = self.jobs();
        if jobs
            .iter()
            .any(|record| record.name == name && record.is_running())
        {
            return Err(GenerateError::NameBusy {
                name: name.to_owned(),
            });
        }
        forget_oldest_finished(&mut jobs, MAXIMUM_REMEMBERED_JOBS, JobRecord::is_running);
        let now_ms = self.clock.now_ms();
        let record = JobRecord {
            job: self.next_job.fetch_add(1, Ordering::Relaxed),
            name: name.to_owned(),
            backend,
            deadline: self.deadline,
            started_ms: now_ms,
            elapsed_ms: None,
            state: JobState::Running,
            task: None,
            app: Some(Arc::downgrade(app)),
        };
        let view = record.view(now_ms);
        jobs.push(record);
        let running = jobs.iter().filter(|record| record.is_running()).count();
        Ok((view, running))
    }

    async fn run(
        &self,
        app: &AppState,
        job: u64,
        request: ImageRequest,
        backend: &dyn ImageBackend,
        reservation: crate::spend::PoolReservation<'_>,
        estimated_supplier: u64,
    ) -> Result<JobView, GenerateError> {
        let outcome = self
            .make_and_store(app, job, &request, backend, reservation, estimated_supplier)
            .await;
        let state = match &outcome {
            Ok((provenance, sidecar)) => JobState::Stored {
                provenance: Box::new(provenance.clone()),
                sidecar: sidecar.clone(),
            },
            Err(error) => JobState::Failed {
                error: error.clone(),
                message: error.to_string(),
            },
        };
        let (view, closed) = self.close_job(job, request.name(), state);
        if let Err(error) = outcome {
            if closed {
                app.record_line_and_echo(
                    ImageGenEvent::Failed {
                        job,
                        name: request.name().to_owned(),
                        error: error.clone(),
                        duration: Duration::from_millis(view.elapsed_ms),
                        backend: backend.name(),
                    }
                    .line(),
                );
            }
            return Err(error);
        }
        Ok(view)
    }

    /// Sets how the job ended and gives its view plus whether this call closed a running record.
    /// A record already closed by `cancel` is left untouched.
    fn close_job(&self, job: u64, name: &str, state: JobState) -> (JobView, bool) {
        let now_ms = self.clock.now_ms();
        let mut jobs = self.jobs();
        // A running job is never forgotten, so its record is there.
        match jobs.iter_mut().find(|record| record.job == job) {
            Some(record) if record.is_running() => {
                record.elapsed_ms = Some(now_ms.saturating_sub(record.started_ms));
                record.state = state;
                record.task = None;
                record.app = None;
                (record.view(now_ms), true)
            }
            Some(record) => (record.view(now_ms), false),
            None => (
                JobView {
                    job,
                    name: name.to_owned(),
                    deadline_ms: saturating_millis(self.deadline),
                    elapsed_ms: 0,
                    state,
                },
                true,
            ),
        }
    }

    async fn make_and_store(
        &self,
        app: &AppState,
        job: u64,
        request: &ImageRequest,
        backend: &dyn ImageBackend,
        reservation: crate::spend::PoolReservation<'_>,
        estimated_supplier: u64,
    ) -> Result<(Provenance, Option<Sidecar>), GenerateError> {
        let (width_px, height_px) = request.aspect().requested_size();
        let base = match request.base() {
            Some(base) => Some(read_picture(app, job, base).await?.map_err(|cause| {
                GenerateError::BaseUnreadable {
                    job,
                    base: base.to_owned(),
                    cause,
                }
            })?),
            None => None,
        };
        let attached = request
            .references()
            .iter()
            .chain(request.things().iter().map(|thing| &thing.picture));
        let mut references =
            Vec::with_capacity(request.references().len() + request.things().len());
        for (index, reference) in attached.enumerate() {
            let mut bytes = read_picture(app, job, reference).await?.map_err(|cause| {
                GenerateError::ReferenceUnreadable {
                    job,
                    reference: reference.clone(),
                    cause,
                }
            })?;
            // A person's sheet shows several views side by side; a picture that is shown the whole
            // sheet can paint each view as another person. An edit is shown the front view alone,
            // and an emergency picture painted anew the full-length one.
            if let Some(view) = person_view(request).filter(|_| index < request.references().len())
            {
                bytes = self
                    .person_view(app, job, request.name(), (reference, view), bytes)
                    .await?;
            }
            references.push(bytes);
        }
        let limits = backend.limits();
        // A size the backend was switched to replaces the shape's own, so the provenance says what
        // was asked of the supplier.
        let requested_px = asked_size(request, backend);
        let backend_request = BackendRequest {
            text: request.sent_text(&limits),
            negative: request.negative_text(&limits),
            width_px,
            height_px,
            base,
            references,
            priority: request.priority(),
        };
        let image = match self.generate(job, &backend_request, backend).await {
            Ok(image) => {
                if !self.is_job_id_running(job) {
                    reservation.release();
                    return Err(GenerateError::Stopped { job: Some(job) });
                }
                image
            }
            Err(error) => {
                if self.is_job_id_running(job)
                    && matches!(
                        &error,
                        GenerateError::Backend {
                            backend: BackendError::Timeout | BackendError::Unreadable { .. },
                            ..
                        }
                    )
                {
                    let (spend_entry, pool_balance) =
                        reservation.commit(crate::spend::SpendCharge {
                            kind: df_commerce::margin::ModelKind::Image,
                            provider: backend.name().to_owned(),
                            model: backend.model_name().to_owned(),
                            supplier_micro_usd: estimated_supplier,
                            seat: None,
                        });
                    app.record_line_and_echo(crate::spend::format_spend_audit_line(
                        &spend_entry,
                        pool_balance,
                    ));
                } else {
                    reservation.release();
                }
                return Err(error);
            }
        };
        // Commit spend immediately once the paid provider returns an image (BEFORE local picture
        // validation or disk storage so a local check/IO failure never un-bills a succeeded call).
        let flat_supplier = df_commerce::margin::image_supplier_micro_usd(
            backend.name(),
            image.width_px,
            image.height_px,
        );
        let supplier_micro_usd = if image.input_tokens.is_some() || image.output_tokens.is_some() {
            let token_supplier = df_commerce::margin::image_token_supplier_micro_usd(
                backend.model_name(),
                image.input_tokens.unwrap_or(0),
                image.output_tokens.unwrap_or(0),
            );
            flat_supplier.max(token_supplier)
        } else {
            flat_supplier
        };
        let (spend_entry, pool_balance) = reservation.commit(crate::spend::SpendCharge {
            kind: df_commerce::margin::ModelKind::Image,
            provider: backend.name().to_owned(),
            model: backend.model_name().to_owned(),
            supplier_micro_usd,
            seat: None,
        });
        app.record_line_and_echo(crate::spend::format_spend_audit_line(
            &spend_entry,
            pool_balance,
        ));
        if let Some(cause) = image.cleanup {
            app.record_line_and_echo(ImageGenEvent::CleanupFailed { job, cause }.line());
        }
        check_picture(&image).map_err(|cause| GenerateError::InvalidPicture { job, cause })?;
        let delivered_px = (image.width_px, image.height_px);
        if !shape_kept(requested_px, delivered_px) {
            app.record_line_and_echo(
                ImageGenEvent::Reshaped {
                    job,
                    name: request.name().to_owned(),
                    asked: requested_px,
                    delivered: delivered_px,
                    backend: backend.name(),
                }
                .line(),
            );
        }
        let file = format!("{}.{}", request.name(), extension_of(&image.mime));
        let directory = media_directory(app.playground().files());
        store_bytes(directory, &file, &image.bytes)
            .await
            .map_err(|failure| GenerateError::StoreFailed {
                job,
                detail: failure.to_string(),
            })?;
        let provenance = Provenance {
            backend: backend.name().to_owned(),
            purpose: request.purpose(),
            aspect: request.aspect(),
            requested_width_px: requested_px.0,
            requested_height_px: requested_px.1,
            prompt: request.prompt().to_owned(),
            sent_text: backend_request.text,
            negative: backend_request.negative,
            duration_ms: saturating_millis(image.duration),
            deadline_ms: saturating_millis(self.deadline),
            width_px: image.width_px,
            height_px: image.height_px,
            mime: image.mime.clone(),
            bytes: u64::try_from(image.bytes.len()).unwrap_or(u64::MAX),
            sha256: image.sha256_hex.clone(),
            input_tokens: image.input_tokens,
            output_tokens: image.output_tokens,
            media_file: file.clone(),
            note: stored_as_delivered_note(&image.mime),
        };
        app.record_line_and_echo(
            ImageGenEvent::Stored {
                job,
                name: request.name().to_owned(),
                file,
                bytes: provenance.bytes,
                width_px: image.width_px,
                height_px: image.height_px,
                duration: image.duration,
                backend: backend.name(),
                sha256_prefix: image.sha256_hex.chars().take(16).collect(),
                tokens_in: image.input_tokens,
                tokens_out: image.output_tokens,
            }
            .line(),
        );
        let sidecar = self.write_provenance(request.name(), &provenance).await;
        Ok((provenance, sidecar))
    }

    /// The `view` of the person's sheet `picture` (its `bytes`) when it is a multi-view sheet,
    /// recorded; the bytes as they are when it has one view.
    async fn person_view(
        &self,
        app: &AppState,
        job: u64,
        name: &str,
        (picture, view): (&str, SheetView),
        bytes: Vec<u8>,
    ) -> Result<Vec<u8>, GenerateError> {
        let unreadable = || GenerateError::ReferenceUnreadable {
            job,
            reference: picture.to_owned(),
            cause: IoCause::from_kind(std::io::ErrorKind::InvalidData),
        };
        let cut =
            tokio::task::spawn_blocking(move || sheet_view(&bytes, view).map(|cut| (cut, bytes)))
                .await
                .map_err(|_| GenerateError::Stopped { job: Some(job) })?
                .map_err(|_| unreadable())?;
        match cut {
            (Some(cut), _) => {
                app.record_line(
                    ImageGenEvent::SheetView {
                        job,
                        name: name.to_owned(),
                        picture: picture.to_owned(),
                        view: view.key(),
                    }
                    .line(),
                );
                Ok(cut)
            }
            (None, whole) => Ok(whole),
        }
    }

    /// Awaits the backend on the job's task. The backend enforces the deadline itself; the host
    /// adds a grace period and then calls the attempt timed out and drops it, which stops the
    /// attempt, so a stuck backend cannot hold a job open forever.
    async fn generate(
        &self,
        job: u64,
        backend_request: &BackendRequest,
        backend: &dyn ImageBackend,
    ) -> Result<GeneratedImage, GenerateError> {
        let limit = self.deadline.saturating_add(self.grace);
        let attempt = backend.generate(backend_request, self.deadline);
        match tokio::time::timeout(limit, attempt).await {
            Ok(generated) => generated.map_err(|backend| GenerateError::Backend {
                job: Some(job),
                backend,
            }),
            Err(_) => Err(GenerateError::Backend {
                job: Some(job),
                backend: BackendError::Timeout,
            }),
        }
    }

    /// Writes `<name>.provenance.json` when a directory was given. A sidecar that is not written
    /// is reported in the job and never fails it: the picture is already stored.
    async fn write_provenance(&self, name: &str, provenance: &Provenance) -> Option<Sidecar> {
        let directory = self.provenance_directory.clone()?;
        let file_name = format!("{name}{PROVENANCE_SUFFIX}");
        let path = directory.join(&file_name);
        let text = serde_json::to_vec_pretty(provenance);
        let written = tokio::task::spawn_blocking(move || {
            crate::atomic_file::write_atomically(&directory, &file_name, &text?)
        })
        .await
        .map_err(|_| IoCause::Other)
        .and_then(|written| written.map_err(|error| IoCause::from_kind(error.kind())));
        Some(match written {
            Ok(()) => Sidecar::Written { path },
            Err(cause) => Sidecar::NotWritten { path, cause },
        })
    }
}

fn extension_of(mime: &str) -> &'static str {
    match mime {
        "image/webp" => "webp",
        "image/jpeg" => "jpg",
        _ => "png",
    }
}

/// The view of a person's multi-view sheet `request` is shown, when it is shown one: the view the
/// caller asked for (`sheet`: a walking figure in a wide view wants the full-length one), else, by
/// the kind of request, an edit the front view and a picture painted anew the whole sheet.
fn person_view(request: &ImageRequest) -> Option<SheetView> {
    match (request.sheet(), request.base()) {
        (Some(SheetPick::Front), _) | (None, Some(_)) => Some(SheetView::Front),
        (Some(SheetPick::FullLength), _) => Some(SheetView::FullLength),
        (Some(SheetPick::Whole), _) | (None, None) => None,
    }
}

/// The bytes of `picture`, a picture of the host's media library, read on the blocking pool, or
/// why it could not be read. The outer error is a reading task that stopped.
async fn read_picture(
    app: &AppState,
    job: u64,
    picture: &str,
) -> Result<Result<Vec<u8>, IoCause>, GenerateError> {
    let path = media_directory(app.playground().files()).join(picture);
    tokio::task::spawn_blocking(move || std::fs::read(path))
        .await
        .map_err(|_| GenerateError::Stopped { job: Some(job) })
        .map(|read| read.map_err(|error| IoCause::from_kind(error.kind())))
}

fn stored_as_delivered_note(mime: &str) -> String {
    format!("stored exactly as delivered ({mime}); the host has no encoder, so a PNG stays a PNG")
}

/// Refuses bytes that are not the picture the backend says they are: the signature must match the
/// type and the size must be real. The media library only checks a picture's size, so this is the
/// one place a text file named `.png` is caught.
pub(crate) fn check_picture(image: &GeneratedImage) -> Result<(), PictureCause> {
    if image.bytes.is_empty() {
        return Err(PictureCause::Empty);
    }
    let signature_matches = match image.mime.as_str() {
        "image/png" => image.bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => image.bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/webp" => {
            image.bytes.len() >= 12
                && &image.bytes[0..4] == b"RIFF"
                && &image.bytes[8..12] == b"WEBP"
        }
        _ => false,
    };
    if !signature_matches {
        return Err(PictureCause::NotOfType {
            mime: image.mime.clone(),
        });
    }
    if image.width_px == 0 || image.height_px == 0 {
        return Err(PictureCause::NoSize);
    }
    Ok(())
}
