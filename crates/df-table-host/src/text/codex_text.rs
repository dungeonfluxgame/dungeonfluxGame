//! The host's second raw text egress: a `df-ai` [`TextBackend`] over the signed-in Codex CLI.
//!
//! A private composition adapter like `responses_text`: it is reached only through the durable
//! text service (`text::TextRuntime`), and owns the executable, the attempt folder and the wire
//! shape. One request is one `codex exec` run: the instructions, the facts as JSON and the order of
//! the pictures go in the prompt; each picture is a file attached with `-i`; the output schema is a
//! file passed with `--output-schema`; the final message is read from `-o`. The run is ephemeral
//! (no saved session), read-only, in a fresh folder outside any repository, with standard input
//! closed, and is killed at the request's deadline. It uses whatever Codex home the host's
//! environment names (`CODEX_HOME`, else Codex's own default) and never reads its credentials. It
//! never retries or resends; prompts, pictures and answers never reach a log. Spawning the child,
//! waiting for it and reading its last message are each one `TEXT codex_step step=.. outcome=ok`
//! line with their time; a file or process step that fails is one `TEXT codex_step step=..
//! outcome=failed .. error_kind=<closed key>` line (a run that wrote no last message is a read
//! that failed with `not_found`). Every file step runs on the blocking pool; only
//! the wait for the child is async.
//!
//! Runs pass one gate ([`CodexGate`]), so no more than `DF_TEXT_CODEX_PARALLEL` of them (one,
//! unless it says more) are under way at once: Codex runs side by side stall one another. The
//! gate has two classes ([`GateClass`], by the operation's kind): a run the player is waiting on
//! goes before every background run that waits (a persona backfill, an item sheet, the frame
//! judge, an identify), and within a class the first to ask goes first. A run under way is never
//! cut short. A request's wait at the gate is one `TEXT gated .. class=player|background
//! waited_ms=<n> limit=<n> outcome=entered` line and counts against its deadline; a request that
//! got no place in time is `outcome=deadline`, runs nothing and ends as `Deadline`.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::Notify;
use tokio::time::Instant;

use df_ai::text::{
    TextBackend, TextOutcome, TextReceipt, TextRequest, TextUsage, UnavailableReason,
};

use super::limits::{DEFAULT_CODEX_PARALLEL_RUNS, MAXIMUM_CODEX_OUTPUT_BYTES};
use super::{facts_text, usage_from};
use crate::environment;

/// The environment variable that names the Codex executable.
pub const EXECUTABLE_VARIABLE: &str = "DF_TEXT_CODEX_EXECUTABLE";
/// The environment variable that names the folder Codex attempts run in.
pub const WORK_DIRECTORY_VARIABLE: &str = "DF_TEXT_CODEX_WORKDIR";
/// The environment variable of extra `codex exec` arguments (space separated), appended after the
/// host's own so they win; it tunes the run without a rebuild.
pub const EXTRA_ARGUMENTS_VARIABLE: &str = "DF_TEXT_CODEX_ARGS";
/// The environment variable that says how many Codex runs the text service has under way at
/// once; without it, or when it is not a number above zero, [`DEFAULT_CODEX_PARALLEL_RUNS`].
pub const PARALLEL_RUNS_VARIABLE: &str = "DF_TEXT_CODEX_PARALLEL";
/// The file in an attempt's folder that `codex exec -o` writes the run's last message to.
pub(super) const LAST_MESSAGE_FILE: &str = "last-message.txt";
/// The file in an attempt's folder that replaces Codex's own agent instructions.
const INSTRUCTIONS_FILE: &str = "instructions.txt";
/// What replaces Codex's agent instructions: the request's own prompt says everything else.
const AGENT_INSTRUCTIONS: &str = "You answer in JSON only.";
/// The features switched off: each adds a tool or prompt text a structured answer never uses
/// (measured: about 24k input tokens per call shrink to about 10k). They are set with `-c
/// features.<name>=false`, which a Codex version without that feature ignores (`--disable` fails).
const DISABLED_FEATURES: [&str; 17] = [
    "plugins",
    "memories",
    "apps",
    "shell_tool",
    "unified_exec",
    "view_image",
    "image_generation",
    "skill_search",
    "goals",
    "tool_suggest",
    "sleep_tool",
    "browser_use",
    "computer_use",
    "in_app_browser",
    "hooks",
    "multi_agent",
    "code_mode_host",
];
/// Configuration overrides that keep the run small and quick.
const CONFIG_OVERRIDES: [&str; 5] = [
    "web_search=\"disabled\"",
    "include_environment_context=false",
    "include_permissions_instructions=false",
    "include_apps_instructions=false",
    "model_reasoning_effort=\"low\"",
];

static NEXT_ATTEMPT: AtomicU64 = AtomicU64::new(0);

/// How many Codex runs `setting` (the value of `PARALLEL_RUNS_VARIABLE`) allows at once: its
/// number when it is one above zero, else [`DEFAULT_CODEX_PARALLEL_RUNS`].
pub fn parallel_runs(setting: Option<&str>) -> usize {
    setting
        .and_then(|value| value.parse().ok())
        .filter(|runs| *runs > 0)
        .unwrap_or(DEFAULT_CODEX_PARALLEL_RUNS)
}

/// Whose wait a text run is, at the gate: a run of [`GateClass::Player`] goes before every
/// waiting run of [`GateClass::Background`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateClass {
    /// The player is waiting on the answer: the story's own calls, a line, a judge of a move.
    Player,
    /// Work nobody waits on: it runs when no player's call is waiting.
    Background,
}

/// The kinds of operation (the part of an operation id before its `:`) that are background
/// work: a persona's backfill and the privacy judge inside it, a looked-at thing's reference
/// sheet and which known thing it is, the frame watch's judge, finding who is where in a
/// picture, and the advice on a new hero model's skeleton (`creation::rig_fit`). Every other
/// operation is one the player waits on.
pub const BACKGROUND_OPERATIONS: [&str; 10] = [
    "backfill",
    "privacy",
    "story_item",
    "story_item_which",
    "frame",
    "identify",
    "rig_fit",
    "bootstrap",
    "town_dossier",
    "harvest",
];

impl GateClass {
    pub const ALL: [Self; 2] = [Self::Player, Self::Background];

    pub fn key(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::Background => "background",
        }
    }

    /// The class of the operation `operation` (an operation key's id, `<kind>:<ordinal>`), by
    /// its kind: [`BACKGROUND_OPERATIONS`] are background, everything else the player's.
    pub fn of_operation(operation: &str) -> Self {
        let kind = operation.split(':').next().unwrap_or(operation);
        if BACKGROUND_OPERATIONS.contains(&kind) {
            Self::Background
        } else {
            Self::Player
        }
    }

    /// The class's place among the gate's queues.
    fn index(self) -> usize {
        match self {
            Self::Player => 0,
            Self::Background => 1,
        }
    }
}

tokio::task_local! {
    /// The class of the text request the running task is submitting ([`in_class`]).
    static SUBMITTING: GateClass;
}

/// Runs `work` (the submission of one text request) as of `class`: a Codex run it comes to waits
/// at the gate in that class.
pub(super) async fn in_class<Work: Future>(class: GateClass, work: Work) -> Work::Output {
    SUBMITTING.scope(class, work).await
}

/// The class of the request the running task is submitting: the player's when none was said, so
/// nothing unlabelled ever waits behind background work.
fn submitting_class() -> GateClass {
    SUBMITTING
        .try_with(|class| *class)
        .unwrap_or(GateClass::Player)
}

/// The places free at a gate and who waits for one, each class in the order it asked.
#[derive(Debug)]
struct Waiting {
    free: usize,
    next_ticket: u64,
    queues: [VecDeque<u64>; 2],
}

/// The gate the Codex text runs of one host pass, so no more than its limit are under way at
/// once. A clone is the same gate (a route for another model keeps it). A place goes to the
/// first waiting run the player waits on, else to the first waiting background run.
#[derive(Debug, Clone)]
pub struct CodexGate {
    waiting: Arc<Mutex<Waiting>>,
    changed: Arc<Notify>,
    limit: usize,
}

/// One run's turn in a gate's queue, given up when it is dropped before it got a place.
struct Ticket<'a> {
    gate: &'a CodexGate,
    id: u64,
    class: GateClass,
    entered: bool,
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        if !self.entered {
            let mut waiting = self.gate.lock();
            waiting.queues[self.class.index()].retain(|id| *id != self.id);
            drop(waiting);
            self.gate.changed.notify_waiters();
        }
    }
}

/// A place at a gate, held while a run lasts and freed when it is dropped.
struct Place(CodexGate);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.lock().free += 1;
        self.0.changed.notify_waiters();
    }
}

impl CodexGate {
    /// A gate that lets `limit` runs through at once, and never fewer than one.
    pub fn new(limit: usize) -> Self {
        let limit = limit.max(1);
        Self {
            waiting: Arc::new(Mutex::new(Waiting {
                free: limit,
                next_ticket: 0,
                queues: [VecDeque::new(), VecDeque::new()],
            })),
            changed: Arc::new(Notify::new()),
            limit,
        }
    }

    /// The gate this process's environment gives (see [`parallel_runs`]).
    pub fn from_environment() -> Self {
        Self::new(parallel_runs(
            environment::text(PARALLEL_RUNS_VARIABLE).as_deref(),
        ))
    }

    /// The gate's record; a poisoned lock still holds a true count (each change is one step).
    fn lock(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for a place as a run of `class`: behind those of its class that asked before it,
    /// and, for a background run, behind every waiting run the player waits on. Dropped while it
    /// waits, it gives its turn up.
    async fn enter(&self, class: GateClass) -> Place {
        let id = {
            let mut waiting = self.lock();
            waiting.next_ticket += 1;
            let id = waiting.next_ticket;
            waiting.queues[class.index()].push_back(id);
            id
        };
        let mut ticket = Ticket {
            gate: self,
            id,
            class,
            entered: false,
        };
        loop {
            // Listening before the look, so a place freed between the two is not missed.
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let mut waiting = self.lock();
                let first = GateClass::ALL
                    .iter()
                    .find_map(|class| waiting.queues[class.index()].front().copied());
                // Reserve 2 slots exclusively for Player work when `limit >= 3` (1 slot when `limit == 2`)
                // so Pass 1 + parallel Pass 2 never queue behind background bootstrap/dossier/harvest jobs.
                let slot_available = match class {
                    GateClass::Player => waiting.free > 0,
                    GateClass::Background => {
                        if self.limit >= 3 {
                            waiting.free > 2
                        } else if self.limit >= 2 {
                            waiting.free > 1
                        } else {
                            waiting.free > 0
                        }
                    }
                };
                if slot_available && first == Some(id) {
                    waiting.free -= 1;
                    waiting.queues[class.index()].pop_front();
                    ticket.entered = true;
                    drop(waiting);
                    // Another place may be free for whoever is first now.
                    self.changed.notify_waiters();
                    return Place(self.clone());
                }
            }
            changed.await;
        }
    }
}

/// The line of one request's wait at a gate of `limit`: labels and milliseconds only.
fn gated_line(
    request: &TextRequest,
    class: GateClass,
    waited: Duration,
    limit: usize,
    entered: bool,
) -> String {
    format!(
        "TEXT gated purpose={} profile={} output={} class={} waited_ms={} limit={limit} \
         outcome={}",
        request.purpose.key(),
        request.profile.as_str(),
        request.output_name,
        class.key(),
        waited.as_millis(),
        if entered { "entered" } else { "deadline" }
    )
}

/// One request's pass through `gate`, in the class the running task submits it as
/// ([`in_class`]): it waits for a place no longer than its deadline, writes the wait as one
/// `TEXT gated` line through `record`, then runs `work` with what is left of the deadline and
/// holds its place until `work` ends. A request that got no place in time runs nothing and ends
/// as `Deadline`. A request dropped while it waits gives its turn up, and one dropped while it
/// runs frees its place.
pub(super) async fn gated<Work, Run>(
    gate: &CodexGate,
    request: &TextRequest,
    record: &(dyn Fn(String) + Send + Sync),
    work: Work,
) -> TextReceipt
where
    Work: FnOnce(Duration) -> Run,
    Run: Future<Output = TextReceipt>,
{
    let asked = Instant::now();
    let class = submitting_class();
    let wait_budget = match class {
        GateClass::Player => request.deadline,
        GateClass::Background => request.deadline.max(Duration::from_secs(180)),
    };
    let place = tokio::time::timeout(wait_budget, gate.enter(class))
        .await
        .ok();
    let waited = asked.elapsed();
    let entered = place.is_some();
    record(gated_line(request, class, waited, gate.limit, entered));
    if !entered {
        // Gate refusal never started a model call — report Interrupted so it is never billed.
        return TextOutcome::Unavailable(UnavailableReason::Interrupted).into();
    }
    let _place = place;
    // Start the execution deadline at gate entry so queued calls get their full budget once running.
    work(request.deadline).await
}

/// Where Codex runs, and the gate its runs pass.
#[derive(Debug, Clone)]
pub struct CodexRoute {
    /// The Codex executable.
    pub executable: PathBuf,
    /// A folder outside any git repository and any folder holding an `AGENTS.md`; each attempt
    /// gets a fresh subfolder and removes it afterwards.
    pub work_root: PathBuf,
    /// An explicit model, or Codex's own default.
    pub model: Option<String>,
    /// The gate every run over this route, and over a clone of it, passes.
    pub gate: CodexGate,
}

impl CodexRoute {
    /// The route this process's environment gives: the executable named by
    /// `EXECUTABLE_VARIABLE` (or `codex` on the path) and the folder named by
    /// `WORK_DIRECTORY_VARIABLE` (or `df-codex-text` in the system's temporary folder), behind
    /// the gate `PARALLEL_RUNS_VARIABLE` sizes. `None` when no executable is named and none is on
    /// the path.
    pub fn from_environment(model: Option<String>) -> Option<Self> {
        let configured = environment::path(EXECUTABLE_VARIABLE);
        let executable = configured
            .as_deref()
            .filter(|path| path.is_file())
            .map(Path::to_path_buf)
            .or_else(|| {
                configured
                    .as_deref()
                    .filter(|path| is_windows_store_codex_path(path))
                    .and_then(|_| resolve_windows_store_codex())
            })
            .or_else(|| on_path("codex"))
            .or_else(resolve_windows_store_codex)?;
        let work_root = environment::path(WORK_DIRECTORY_VARIABLE)
            .unwrap_or_else(|| std::env::temp_dir().join("df-codex-text"));
        Some(Self {
            executable,
            work_root,
            model,
            gate: CodexGate::from_environment(),
        })
    }
}

/// Whether `path` looks like a versioned Windows Store `OpenAI.Codex_*` package path that can go
/// stale after an automatic Microsoft Store update.
pub(crate) fn is_windows_store_codex_path(path: &Path) -> bool {
    let text = path.to_string_lossy().to_ascii_lowercase();
    text.contains("windowsapps") && text.contains("openai.codex_")
}

/// Resolves the latest installed Microsoft Store `OpenAI.Codex` CLI executable on Windows so
/// automatic Windows Store app updates never leave a stale version path offline.
#[cfg(windows)]
pub(crate) fn resolve_windows_store_codex() -> Option<PathBuf> {
    let candidate_in = |root: &Path| -> Option<PathBuf> {
        [
            root.join("app").join("resources").join("codex.exe"),
            root.join("codex.exe"),
        ]
        .into_iter()
        .find(|candidate| candidate.is_file())
    };
    if let Ok(output) = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-AppxPackage -Name 'OpenAI.Codex' -ErrorAction SilentlyContinue | Sort-Object Version -Descending | Select-Object -First 1).InstallLocation",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        && output.status.success()
    {
        let location = String::from_utf8_lossy(&output.stdout);
        let trimmed = location.trim();
        if !trimmed.is_empty()
            && let Some(found) = candidate_in(Path::new(trimmed))
        {
            return Some(found);
        }
    }
    let windows_apps = Path::new(r"C:\Program Files\WindowsApps");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(windows_apps)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.to_ascii_lowercase().starts_with("openai.codex_"))
        })
        .collect();
    dirs.sort();
    dirs.into_iter().rev().find_map(|dir| candidate_in(&dir))
}

#[cfg(not(windows))]
pub(crate) fn resolve_windows_store_codex() -> Option<PathBuf> {
    None
}

fn on_path(name: &str) -> Option<PathBuf> {
    let paths = environment::path(environment::PATH_VARIABLE)?;
    std::env::split_paths(&paths).find_map(|folder| {
        [format!("{name}.exe"), name.to_owned()]
            .into_iter()
            .map(|file| folder.join(file))
            .find(|path| path.is_file())
    })
}

/// A Codex backend; without a route every request is `Unavailable(Configuration)`.
pub struct CodexTextBackend {
    route: Option<CodexRoute>,
    record: Arc<dyn Fn(String) + Send + Sync>,
}

impl CodexTextBackend {
    /// A backend over `route` that writes its `TEXT codex_step` lines through `record`.
    pub fn new(route: Option<CodexRoute>, record: Arc<dyn Fn(String) + Send + Sync>) -> Self {
        Self { route, record }
    }
}

/// The prompt of `request`: its instructions, its facts as JSON, and the order of the attached
/// pictures by label.
pub fn prompt(request: &TextRequest) -> String {
    let mut text = format!(
        "{}\n\n{}\n",
        request.instructions.trim(),
        facts_text(request)
    );
    if !request.images.is_empty() {
        text.push_str("\nThe attached images are, in order:\n");
        for (number, image) in request.images.iter().enumerate() {
            text.push_str(&format!("{}. {}\n", number + 1, image.label));
        }
    }
    text.push_str("\nDo not run commands or edit files. Reply with only the JSON object.");
    text
}

fn extension(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/webp" => "webp",
        _ => "jpg",
    }
}

/// The usage of the run's `turn.completed` event, if it reported one.
pub fn usage(events: &str) -> Option<TextUsage> {
    let usage = events
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event.get("type").and_then(Value::as_str) == Some("turn.completed"))
        .find_map(|event| event.get("usage").cloned())?;
    let count = |name: &str| usage.get(name).and_then(Value::as_u64);
    usage_from(
        None,
        count("input_tokens"),
        count("output_tokens"),
        count("cached_input_tokens"),
        count("reasoning_output_tokens"),
    )
}

/// The answer in the run's last message: one JSON object, alone or in a fenced block.
pub fn answer(message: &str) -> Option<Value> {
    let trimmed = message.trim();
    let inner = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|rest| rest.strip_suffix("```"))
        .unwrap_or(trimmed);
    serde_json::from_str::<Value>(inner.trim())
        .ok()
        .filter(Value::is_object)
}

/// The outcome of a finished run, from its exit, its last message and its event stream: an object
/// answer is `Answered`; a run that said its login is missing or refused is an authentication
/// refusal; a run that said, on stderr or in its event stream (`turn.failed`), that its model is
/// not supported is a configuration refusal; a run that
/// ended without an answer may have been served, so it is `Unknown` (never resent); a message
/// that is not an object is `Invalid`.
pub fn receipt(succeeded: bool, message: Option<&str>, events: &str, errors: &str) -> TextReceipt {
    let spent = usage(events);
    let outcome = match message.map(answer) {
        Some(Some(value)) => TextOutcome::Answered(value),
        Some(None) => TextOutcome::Invalid,
        None => {
            let lowered = errors.to_ascii_lowercase();
            if !succeeded
                && (lowered.contains("not logged in")
                    || lowered.contains("login")
                    || lowered.contains("unauthorized")
                    || lowered.contains("401"))
            {
                TextOutcome::Unavailable(UnavailableReason::Authentication)
            } else if lowered.contains("model is not supported")
                || events
                    .to_ascii_lowercase()
                    .contains("model is not supported")
            {
                // The run named a model the account cannot use and did no work: a definite
                // refusal of the route's configuration, not an unknown outcome.
                TextOutcome::Unavailable(UnavailableReason::Configuration)
            } else {
                TextOutcome::Unknown
            }
        }
    };
    TextReceipt {
        outcome,
        usage: spent,
    }
}

fn bounded(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&bytes[..bytes.len().min(MAXIMUM_CODEX_OUTPUT_BYTES)]).into_owned()
}

/// One attempt's folder: made fresh, removed by `remove`, whose failure the run records. A folder
/// dropped without `remove` (a step failed while preparing it) is removed on drop.
struct AttemptFolder {
    path: PathBuf,
    removed: bool,
}

impl AttemptFolder {
    fn new(root: &Path) -> std::io::Result<Self> {
        let number = NEXT_ATTEMPT.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!("attempt-{}-{number}", std::process::id()));
        std::fs::create_dir_all(&path)?;
        Ok(Self {
            path,
            removed: false,
        })
    }

    fn remove(mut self) -> std::io::Result<()> {
        self.removed = true;
        std::fs::remove_dir_all(&self.path)
    }
}

impl Drop for AttemptFolder {
    fn drop(&mut self) {
        if !self.removed {
            // Only a preparation that failed half-way gets here, and that failure is already
            // recorded; a second line for its temporary folder would say nothing new.
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// A step of a run whose file or process work can fail, as its `TEXT codex_step` line names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RunStep {
    /// The blocking task that prepares or finishes the attempt stopped without an answer.
    Task,
    Folder,
    Schema,
    Picture,
    Spawn,
    Wait,
    /// Reading the run's last message.
    Read,
    /// Removing the attempt's folder after the run.
    Cleanup,
}

impl RunStep {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Folder => "folder",
            Self::Schema => "schema",
            Self::Picture => "picture",
            Self::Spawn => "spawn",
            Self::Wait => "wait",
            Self::Read => "read",
            Self::Cleanup => "cleanup",
        }
    }

    /// This step's failure with `error` as its cause.
    fn failed(self, error: std::io::Error) -> StepError {
        StepError { step: self, error }
    }
}

/// Why a run step failed, as its line names it: a closed reading of the file or process error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StepCause {
    NotFound,
    PermissionDenied,
    TimedOut,
    Interrupted,
    StorageFull,
    InvalidData,
    Other,
}

impl StepCause {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::PermissionDenied => "permission_denied",
            Self::TimedOut => "timed_out",
            Self::Interrupted => "interrupted",
            Self::StorageFull => "storage_full",
            Self::InvalidData => "invalid_data",
            Self::Other => "other",
        }
    }

    pub(super) fn from_kind(kind: std::io::ErrorKind) -> Self {
        use std::io::ErrorKind;
        match kind {
            ErrorKind::NotFound => Self::NotFound,
            ErrorKind::PermissionDenied => Self::PermissionDenied,
            ErrorKind::TimedOut => Self::TimedOut,
            ErrorKind::Interrupted => Self::Interrupted,
            ErrorKind::StorageFull => Self::StorageFull,
            ErrorKind::InvalidData | ErrorKind::InvalidInput => Self::InvalidData,
            _ => Self::Other,
        }
    }
}

/// One `TEXT codex_step` line: the step, whether it held, its time and, for a failure, its cause.
pub(super) fn step_line(step: RunStep, duration_ms: u128, failed: Option<StepCause>) -> String {
    match failed {
        None => format!(
            "TEXT codex_step step={} outcome=ok duration_ms={duration_ms}",
            step.key()
        ),
        Some(cause) => format!(
            "TEXT codex_step step={} outcome=failed duration_ms={duration_ms} error_kind={}",
            step.key(),
            cause.key()
        ),
    }
}

/// A run step that failed, and the file or process error it gave.
#[derive(Debug)]
pub(super) struct StepError {
    pub(super) step: RunStep,
    pub(super) error: std::io::Error,
}

impl std::fmt::Display for StepError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "the codex run's {} step failed: {}",
            self.step.key(),
            self.error
        )
    }
}

impl std::error::Error for StepError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// One attempt's files, written before the run.
pub(super) struct PreparedAttempt {
    folder: AttemptFolder,
    schema: PathBuf,
    instructions: PathBuf,
    last: PathBuf,
    pictures: Vec<PathBuf>,
}

/// Makes the attempt's folder and writes the schema and each picture (with its file extension).
/// Blocks on files: call it from a blocking task.
pub(super) fn prepare(
    root: &Path,
    schema_text: &str,
    images: &[(&'static str, Vec<u8>)],
) -> Result<PreparedAttempt, StepError> {
    let folder = AttemptFolder::new(root).map_err(|error| RunStep::Folder.failed(error))?;
    let schema = folder.path.join("schema.json");
    let last = folder.path.join(LAST_MESSAGE_FILE);
    std::fs::write(&schema, schema_text).map_err(|error| RunStep::Schema.failed(error))?;
    let instructions = folder.path.join(INSTRUCTIONS_FILE);
    std::fs::write(&instructions, AGENT_INSTRUCTIONS)
        .map_err(|error| RunStep::Schema.failed(error))?;
    let mut pictures = Vec::new();
    for (number, (extension, bytes)) in images.iter().enumerate() {
        let path = folder
            .path
            .join(format!("picture-{:02}.{extension}", number + 1));
        std::fs::write(&path, bytes).map_err(|error| RunStep::Picture.failed(error))?;
        pictures.push(path);
    }
    Ok(PreparedAttempt {
        folder,
        schema,
        instructions,
        last,
        pictures,
    })
}

/// What finishing an attempt found: the run's last message, if it left one, and every step that
/// failed on the way (reading the message, removing the folder).
pub(super) struct Finished {
    pub(super) message: Option<String>,
    pub(super) failures: Vec<StepError>,
}

/// Hard per-stream cap when reading a Codex child's stdout or stderr (`8 MiB`, strictly within
/// [`MAXIMUM_CODEX_OUTPUT_BYTES`]) so a noisy child cannot exhaust host memory.
const MAX_CODEX_STREAM_BYTES: usize = 8 * 1024 * 1024;
/// Hard cap on the size of the Codex `--output-last-message` file (`4 MiB`).
const MAX_LAST_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
/// Minimal parent environment variables forwarded to the `codex` subprocess after `env_clear()`.
const CODEX_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "CODEX_HOME",
    "TMPDIR",
    "TEMP",
    "TMP",
    "SYSTEMROOT",
    "COMSPEC",
    "APPDATA",
    "LOCALAPPDATA",
    "LANG",
    "LC_ALL",
];

#[cfg(unix)]
const O_NOFOLLOW: i32 = {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(target_arch = "arm", target_arch = "aarch64"),
    ))]
    {
        0o100_000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(target_arch = "arm", target_arch = "aarch64")),
    ))]
    {
        0o400_000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android",
    )))]
    {
        0
    }
};

#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

fn is_symlink_or_reparse(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        metadata.file_type().is_symlink()
            || (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn read_bounded_regular_file(path: &Path, max_bytes: usize) -> std::io::Result<String> {
    let link_meta = std::fs::symlink_metadata(path)?;
    if is_symlink_or_reparse(&link_meta) || !link_meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "last message path is not a regular file",
        ));
    }
    let max_u64 = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    if link_meta.len() > max_u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "last message exceeded maximum size",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        if O_NOFOLLOW != 0 {
            options.custom_flags(O_NOFOLLOW);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let opened_meta = file.metadata()?;
    if is_symlink_or_reparse(&opened_meta) || !opened_meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "last message path is not a regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(max_u64.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "last message exceeded maximum size",
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "non-UTF-8 last message"))
}

fn is_codex_allowed_env_name(name: &str) -> bool {
    CODEX_ENV_ALLOWLIST
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(name))
}

fn filtered_codex_env<I, K, V>(vars: I) -> Vec<(OsString, OsString)>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<OsString>,
    V: Into<OsString>,
{
    vars.into_iter()
        .filter_map(|(k, v)| {
            let key: OsString = k.into();
            let name = key.to_str()?;
            is_codex_allowed_env_name(name).then(|| (key, v.into()))
        })
        .collect()
}

fn toml_string_value(raw: &str) -> String {
    // Use a TOML literal string only when the path has no single quote or control bytes;
    // otherwise quote as a TOML basic string via JSON string escaping so `'` or control chars can
    // never break out of `-c model_instructions_file=...`.
    let literal_safe = !raw.bytes().any(|b| b == b'\'' || b < 0x20 || b == 0x7f);
    if literal_safe {
        format!("'{raw}'")
    } else {
        serde_json::to_string(raw).unwrap_or_else(|_| "\"\"".to_owned())
    }
}

async fn read_bounded_stream<R: AsyncRead + Unpin>(
    reader: Option<R>,
    limit: usize,
) -> std::io::Result<Vec<u8>> {
    let Some(mut reader) = reader else {
        return Ok(Vec::new());
    };
    let cap = limit.min(MAXIMUM_CODEX_OUTPUT_BYTES);
    let mut kept = Vec::new();
    (&mut reader)
        .take(u64::try_from(cap.saturating_add(1)).unwrap_or(u64::MAX))
        .read_to_end(&mut kept)
        .await?;
    if kept.len() > cap {
        kept.truncate(cap);
        // Drain any remaining bytes into a sink so the child never stalls on a full OS pipe.
        let _ = tokio::io::copy(&mut reader, &mut tokio::io::sink()).await;
    }
    Ok(kept)
}

/// Reads the run's last message and then removes the attempt's folder, on the blocking pool. A
/// failed removal is reported and never hides the message.
pub(super) async fn finish(attempt: PreparedAttempt) -> Finished {
    tokio::task::spawn_blocking(move || {
        let mut failures = Vec::new();
        let message = match read_bounded_regular_file(&attempt.last, MAX_LAST_MESSAGE_BYTES) {
            Ok(text) => Some(text),
            // No message file means the run gave no answer, which `receipt` makes `Unknown`.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                failures.push(RunStep::Read.failed(error));
                None
            }
        };
        if let Err(error) = attempt.folder.remove() {
            failures.push(RunStep::Cleanup.failed(error));
        }
        Finished { message, failures }
    })
    .await
    .unwrap_or_else(|error| Finished {
        message: None,
        failures: vec![RunStep::Task.failed(std::io::Error::other(error))],
    })
}

/// The words of the extra-arguments setting, in order.
pub fn extra_arguments(setting: Option<&str>) -> Vec<String> {
    setting
        .map(|text| text.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The arguments that make a run lean, in the order they are given: the disabled features, the
/// configuration overrides and the instructions file (quoted safely as TOML so a path containing
/// `'` or control characters can never break out of `-c`).
pub(super) fn lean_arguments(instructions: &Path) -> Vec<String> {
    let mut arguments = Vec::new();
    for feature in DISABLED_FEATURES {
        arguments.extend(["-c".to_owned(), format!("features.{feature}=false")]);
    }
    for setting in CONFIG_OVERRIDES {
        arguments.extend(["-c".to_owned(), setting.to_owned()]);
    }
    let path_text = instructions.to_string_lossy();
    let quoted = toml_string_value(&path_text);
    arguments.extend(["-c".to_owned(), format!("model_instructions_file={quoted}")]);
    arguments
}

/// The `codex exec` command of one attempt.
/// The prompt argument that tells `codex exec` to read the prompt from standard input.
const PROMPT_FROM_STDIN: &str = "-";

fn command(route: &CodexRoute, attempt: &PreparedAttempt) -> tokio::process::Command {
    let executable =
        if !route.executable.is_file() && is_windows_store_codex_path(&route.executable) {
            resolve_windows_store_codex().unwrap_or_else(|| route.executable.clone())
        } else {
            route.executable.clone()
        };
    let mut command = tokio::process::Command::new(&executable);
    command
        .env_clear()
        .envs(filtered_codex_env(std::env::vars_os()))
        .current_dir(&attempt.folder.path)
        .arg("exec")
        .args(["--skip-git-repo-check", "--ephemeral", "--json"])
        .args(["--sandbox", "read-only", "--color", "never"])
        .args(lean_arguments(&attempt.instructions))
        .arg("--output-schema")
        .arg(&attempt.schema)
        .arg("--output-last-message")
        .arg(&attempt.last);
    if let Some(model) = &route.model {
        command.args(["--model", model]);
    }
    command.args(extra_arguments(
        environment::text(EXTRA_ARGUMENTS_VARIABLE).as_deref(),
    ));
    // The prompt is read from standard input (`-`): as an argument it would be cut off by the
    // command-line limit (32,767 characters on Windows), which a keeper's price tables reach.
    command.arg(PROMPT_FROM_STDIN);
    for picture in &attempt.pictures {
        command.arg("--image").arg(picture);
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

impl CodexTextBackend {
    /// Records `step`, begun at `started`, as held (`failed` is `None`) or failed.
    fn record_step(&self, step: RunStep, started: Instant, failed: Option<&std::io::Error>) {
        let cause = failed.map(|error| StepCause::from_kind(error.kind()));
        (self.record)(step_line(step, started.elapsed().as_millis(), cause));
    }

    /// Finishes the attempt and records each step that failed; returns the run's last message and
    /// whether reading it held.
    async fn finish_recorded(&self, attempt: PreparedAttempt) -> (Option<String>, bool) {
        let started = Instant::now();
        let finished = finish(attempt).await;
        finished
            .failures
            .iter()
            .for_each(|failure| self.record_step(failure.step, started, Some(&failure.error)));
        let read = !finished
            .failures
            .iter()
            .any(|failure| matches!(failure.step, RunStep::Read | RunStep::Task));
        (finished.message, read)
    }

    /// One Codex run of `request`, ended at `deadline` (what the request's wait at the gate left
    /// of its own).
    async fn run(
        &self,
        route: &CodexRoute,
        request: &TextRequest,
        deadline: Duration,
    ) -> TextReceipt {
        let configuration = || TextOutcome::Unavailable(UnavailableReason::Configuration).into();
        let root = route.work_root.clone();
        let schema_text = request.output_schema.to_string();
        let images: Vec<(&'static str, Vec<u8>)> = request
            .images
            .iter()
            .map(|image| (extension(image.media_type.mime()), image.bytes.clone()))
            .collect();
        let preparing = Instant::now();
        let prepared = tokio::task::spawn_blocking(move || prepare(&root, &schema_text, &images))
            .await
            .unwrap_or_else(|error| Err(RunStep::Task.failed(std::io::Error::other(error))));
        let attempt = match prepared {
            Ok(attempt) => attempt,
            Err(failure) => {
                self.record_step(failure.step, preparing, Some(&failure.error));
                return configuration();
            }
        };
        let spawning = Instant::now();
        let mut child = match command(route, &attempt).spawn() {
            Ok(child) => child,
            Err(error) => {
                self.record_step(RunStep::Spawn, spawning, Some(&error));
                // Nothing ran, so there is no message; only the folder's removal matters here.
                self.finish_recorded(attempt).await;
                return configuration();
            }
        };
        // The prompt goes in whole, then standard input is closed so the run starts.
        // A child that stops reading cannot hold the write past the request's deadline.
        let written = match child.stdin.take() {
            Some(mut input) => {
                match tokio::time::timeout(deadline, input.write_all(prompt(request).as_bytes()))
                    .await
                {
                    Ok(written) => written,
                    Err(_) => Err(std::io::Error::from(std::io::ErrorKind::TimedOut)),
                }
            }
            None => Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe)),
        };
        if let Err(error) = written {
            self.record_step(RunStep::Spawn, spawning, Some(&error));
            self.finish_recorded(attempt).await;
            return configuration();
        }
        self.record_step(RunStep::Spawn, spawning, None);
        // The text service has already bounded the deadline (`df_ai::text::TextLimits`). Read
        // stdout and stderr with a strict byte bound concurrently with waiting on the child so a
        // noisy process can neither OOM the host nor deadlock on a full pipe; the child is killed
        // when the timed-out future drops it.
        let waiting = Instant::now();
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let waited = tokio::time::timeout(deadline, async {
            tokio::try_join!(
                child.wait(),
                read_bounded_stream(stdout_pipe, MAX_CODEX_STREAM_BYTES),
                read_bounded_stream(stderr_pipe, MAX_CODEX_STREAM_BYTES),
            )
        })
        .await;
        match &waited {
            Ok(Ok(_)) => self.record_step(RunStep::Wait, waiting, None),
            Ok(Err(error)) => self.record_step(RunStep::Wait, waiting, Some(error)),
            Err(_) => {
                let timed_out = std::io::Error::from(std::io::ErrorKind::TimedOut);
                self.record_step(RunStep::Wait, waiting, Some(&timed_out));
            }
        }
        let reading = Instant::now();
        let (message, read) = self.finish_recorded(attempt).await;
        if read {
            // A run that wrote no last message left nothing to read.
            let unwritten = message
                .is_none()
                .then(|| std::io::Error::from(std::io::ErrorKind::NotFound));
            self.record_step(RunStep::Read, reading, unwritten.as_ref());
        }
        match waited {
            Err(_) => TextOutcome::Deadline.into(),
            Ok(Err(_)) => TextOutcome::Unknown.into(),
            Ok(Ok((status, stdout, stderr))) => receipt(
                status.success(),
                message.as_deref().filter(|text| !text.trim().is_empty()),
                &bounded(&stdout),
                &bounded(&stderr),
            ),
        }
    }
}

impl TextBackend for CodexTextBackend {
    async fn complete(&self, request: &TextRequest) -> TextReceipt {
        let Some(route) = &self.route else {
            return TextOutcome::Unavailable(UnavailableReason::Configuration).into();
        };
        let run = |deadline| self.run(route, request, deadline);
        gated(&route.gate, request, self.record.as_ref(), run).await
    }
}

#[cfg(test)]
mod hardening_tests {
    use std::path::Path;

    use super::{
        filtered_codex_env, lean_arguments, read_bounded_regular_file, read_bounded_stream,
    };

    #[test]
    fn codex_env_allowlist_strips_secrets_and_preserves_minimal_runtime_vars() {
        let parent = vec![
            ("PATH", "/usr/bin"),
            ("CODEX_HOME", "/tmp/codex"),
            ("HOME", "/home/user"),
            ("SystemRoot", r"C:\Windows"),
            ("STRIPE_SECRET_KEY", "sk_live_secret"),
            ("OPENAI_API_KEY", "sk-openai-secret"),
            ("DATABASE_URL", "postgres://user:pass@host/db"),
            ("DF_BATTLE_SEAT_SECRET", "supersecret-battle-key"),
            ("ELEVENLABS_API_KEY", "xi-secret"),
        ];
        let kept: Vec<(String, String)> = filtered_codex_env(parent)
            .into_iter()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                )
            })
            .collect();
        let keys: Vec<&str> = kept.iter().map(|(k, _)| k.as_str()).collect();
        assert!(keys.contains(&"PATH"));
        assert!(keys.contains(&"CODEX_HOME"));
        assert!(keys.contains(&"HOME"));
        assert!(keys.contains(&"SystemRoot"));
        for secret in [
            "STRIPE_SECRET_KEY",
            "OPENAI_API_KEY",
            "DATABASE_URL",
            "DF_BATTLE_SEAT_SECRET",
            "ELEVENLABS_API_KEY",
        ] {
            assert!(!keys.contains(&secret), "secret {secret} must be stripped");
        }
    }

    #[test]
    fn lean_arguments_quotes_paths_containing_single_quote_or_control_chars_as_toml_basic_string() {
        let tricky = Path::new(r"C:\Users\O'Reilly\instructions.txt");
        let args = lean_arguments(tricky);
        let last = args.last().expect("instructions override");
        assert_eq!(
            last,
            r#"model_instructions_file="C:\\Users\\O'Reilly\\instructions.txt""#
        );

        let with_newline = Path::new("/tmp/a'b\nc/instructions.txt");
        let args_nl = lean_arguments(with_newline);
        let last_nl = args_nl.last().expect("instructions override");
        assert!(
            !last_nl.contains('\n'),
            "control characters must be escaped: {last_nl}"
        );
        assert!(last_nl.starts_with("model_instructions_file=\""));
        assert!(last_nl.ends_with('"'));
    }

    #[test]
    fn read_bounded_regular_file_rejects_oversized_and_symlink_last_message() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ok_file = dir.path().join("ok.txt");
        std::fs::write(&ok_file, r#"{"ok":true}"#).expect("write ok");
        assert_eq!(
            read_bounded_regular_file(&ok_file, 64).expect("reads small regular file"),
            r#"{"ok":true}"#
        );

        let big_file = dir.path().join("big.txt");
        std::fs::write(&big_file, vec![b'a'; 256]).expect("write big");
        let err = read_bounded_regular_file(&big_file, 64).expect_err("oversized must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);

        let link_file = dir.path().join("link.txt");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&ok_file, &link_file).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&ok_file, &link_file).is_ok();
        if linked {
            let err = read_bounded_regular_file(&link_file, 64).expect_err("symlink must fail");
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        }
    }

    #[tokio::test]
    async fn read_bounded_stream_caps_retained_bytes_and_drains_excess() {
        let noisy = vec![b'x'; 2048];
        let kept = read_bounded_stream(Some(noisy.as_slice()), 128)
            .await
            .expect("bounded read succeeds");
        assert_eq!(kept.len(), 128);
    }
}
