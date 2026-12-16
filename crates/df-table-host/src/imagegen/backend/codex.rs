//! The Codex CLI image backend: settings, precondition checks, one-shot configuration, and
//! prompt negative-folding helpers.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::future::BoxFuture;

use df_imagery::oneshot::{self, OneShotConfig, OneShotError, OneShotRequest};

use super::{
    AGENT_MODEL_VARIABLE, BackendError, BackendLimits, CODEX_HOME_VARIABLE, CONFIG_FILE,
    EXECUTABLE_VARIABLE, EXTRA_ARGUMENTS_VARIABLE, ImageBackend, REASONING_EFFORT_VARIABLE,
    WORK_DIRECTORY_VARIABLE,
};
use crate::imagegen::limits::CODEX_MAXIMUM_PICTURES;
use crate::imagegen::model::{BackendRequest, GeneratedImage};
use crate::io_cause::IoCause;

/// The login file a signed-in Codex home holds. Its presence is checked; it is never read.
const LOGIN_FILE: &str = "auth.json";

/// Where the Codex backend runs and with which home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexSettings {
    /// An explicit executable; `None` looks for `codex` on `PATH`.
    pub executable: Option<PathBuf>,
    /// The directories of `PATH`, searched when there is no explicit executable.
    pub path_directories: Vec<PathBuf>,
    /// `CODEX_HOME` as this process has it.
    pub codex_home: Option<PathBuf>,
    /// Where each attempt gets a folder of its own.
    pub work_root: PathBuf,
    pub agent_model: Option<String>,
}

/// The folder a plain `df-table serve` uses for Codex image attempts.
pub fn default_work_root() -> PathBuf {
    std::env::temp_dir().join("df-codex-image-jobs")
}

impl CodexSettings {
    /// The settings this process's environment gives.
    pub fn from_process_environment() -> Self {
        Self {
            executable: crate::environment::path(EXECUTABLE_VARIABLE),
            path_directories: crate::environment::path(crate::environment::PATH_VARIABLE)
                .map(|path| std::env::split_paths(&path).collect())
                .unwrap_or_default(),
            codex_home: crate::environment::path(CODEX_HOME_VARIABLE),
            work_root: crate::environment::path(WORK_DIRECTORY_VARIABLE)
                .unwrap_or_else(default_work_root),
            agent_model: crate::environment::text(AGENT_MODEL_VARIABLE),
        }
    }
}

/// Splits a whitespace-separated extra-arguments env setting into individual CLI tokens.
pub fn extra_arguments(setting: Option<&str>) -> Vec<String> {
    setting
        .map(|text| text.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The real backend: the Codex CLI image tool, through the image service's backend.
#[derive(Debug, Clone)]
pub struct CodexBackend {
    settings: CodexSettings,
    extra_args: Vec<String>,
    reasoning_effort: Option<String>,
}

fn first_existing(directories: &[PathBuf]) -> Option<PathBuf> {
    let name = if cfg!(windows) { "codex.exe" } else { "codex" };
    directories
        .iter()
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
}

/// The first folder at or above `start` that makes it unfit for Codex turns: a git repository, or
/// a folder with an `AGENTS.md` whose instructions the turn would pick up.
fn unfit_ancestor(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|folder| folder.join(".git").exists() || folder.join("AGENTS.md").exists())
        .map(Path::to_path_buf)
}

impl CodexBackend {
    pub fn new(settings: CodexSettings) -> Self {
        Self {
            settings,
            extra_args: Vec::new(),
            reasoning_effort: None,
        }
    }

    /// Builds a Codex backend from the process environment, including optional runtime tuning
    /// from `DF_IMAGERY_CODEX_ARGS` and `DF_IMAGERY_CODEX_EFFORT`.
    pub fn from_process_environment() -> Self {
        Self::new(CodexSettings::from_process_environment())
            .with_extra_args(extra_arguments(
                crate::environment::text(EXTRA_ARGUMENTS_VARIABLE).as_deref(),
            ))
            .with_reasoning_effort(crate::environment::text(REASONING_EFFORT_VARIABLE))
    }

    #[must_use]
    pub fn with_extra_args(mut self, extra_args: Vec<String>) -> Self {
        self.extra_args = extra_args;
        self
    }

    #[must_use]
    pub fn with_reasoning_effort(mut self, reasoning_effort: Option<String>) -> Self {
        self.reasoning_effort = reasoning_effort;
        self
    }

    fn executable(&self) -> Result<PathBuf, BackendError> {
        if let Some(explicit) = &self.settings.executable {
            if explicit.is_absolute() && explicit.is_file() {
                return Ok(explicit.clone());
            }
            if crate::text::codex_text::is_windows_store_codex_path(explicit)
                && let Some(resolved) = crate::text::codex_text::resolve_windows_store_codex()
                    .or_else(|| first_existing(&self.settings.path_directories))
            {
                return Ok(resolved);
            }
            return Err(BackendError::ExecutableNotAFile {
                path: explicit.clone(),
            });
        }
        first_existing(&self.settings.path_directories)
            .or_else(|| {
                (!self.settings.path_directories.is_empty())
                    .then(crate::text::codex_text::resolve_windows_store_codex)
                    .flatten()
            })
            .ok_or(BackendError::ExecutableNotOnPath)
    }

    fn signed_in_home(&self) -> Result<&Path, BackendError> {
        let home = self
            .settings
            .codex_home
            .as_deref()
            .ok_or(BackendError::NoCodexHome)?;
        if !home.join(LOGIN_FILE).is_file() {
            return Err(BackendError::NoLogin {
                home: home.to_path_buf(),
            });
        }
        if home.join(CONFIG_FILE).exists() {
            return Err(BackendError::HomeHasConfig {
                home: home.to_path_buf(),
            });
        }
        Ok(home)
    }

    fn work_root(&self) -> Result<&Path, BackendError> {
        let root = self.settings.work_root.as_path();
        if !root.is_absolute() {
            return Err(BackendError::WorkRootNotAbsolute {
                path: root.to_path_buf(),
            });
        }
        std::fs::create_dir_all(root).map_err(|error| BackendError::WorkRootUnmakeable {
            path: root.to_path_buf(),
            io_cause: IoCause::from_kind(error.kind()),
        })?;
        if let Some(folder) = unfit_ancestor(root) {
            return Err(BackendError::WorkRootUnfit {
                path: root.to_path_buf(),
                folder,
            });
        }
        Ok(root)
    }

    /// The one-shot setup for an attempt within `deadline`, after every precondition. It looks at
    /// files and may create the work folder: call it on the blocking pool.
    pub(super) fn one_shot_config(
        &self,
        deadline: Duration,
    ) -> Result<OneShotConfig, BackendError> {
        let executable = self.executable()?;
        let work_root = self.work_root()?.to_path_buf();
        let codex_home = self.signed_in_home()?.to_path_buf();
        Ok(OneShotConfig {
            executable,
            work_root,
            agent_model: self.settings.agent_model.clone(),
            codex_home: Some(codex_home),
            extra_args: self.extra_args.clone(),
            reasoning_effort: self.reasoning_effort.clone(),
            deadline,
        })
    }
}

impl ImageBackend for CodexBackend {
    fn name(&self) -> &'static str {
        oneshot::BACKEND_NAME
    }

    fn check(&self) -> Result<(), BackendError> {
        self.executable()?;
        self.signed_in_home()?;
        self.work_root()?;
        Ok(())
    }

    fn codex_home_set(&self) -> bool {
        self.settings.codex_home.is_some()
    }

    /// Codex has no negative prompt, so what a picture must not show goes into its text.
    fn limits(&self) -> BackendLimits {
        BackendLimits {
            maximum_pictures: CODEX_MAXIMUM_PICTURES,
            ..BackendLimits::REQUEST
        }
    }

    fn generate<'a>(
        &'a self,
        request: &'a BackendRequest,
        deadline: Duration,
    ) -> BoxFuture<'a, Result<GeneratedImage, BackendError>> {
        Box::pin(async move {
            let backend = self.clone();
            let config = tokio::task::spawn_blocking(move || backend.one_shot_config(deadline))
                .await
                .map_err(|_| BackendError::Internal)??;
            let one_shot = OneShotRequest {
                prompt: codex_prompt(request),
                width_px: request.width_px,
                height_px: request.height_px,
                base: request.base.clone(),
                references: request.references.clone(),
            };
            let image = oneshot::generate(&config, &one_shot)
                .await
                .map_err(backend_error)?;
            Ok(GeneratedImage {
                bytes: image.bytes,
                mime: image.mime.to_owned(),
                width_px: image.width_px,
                height_px: image.height_px,
                sha256_hex: image.sha256_hex,
                duration: image.elapsed,
                input_tokens: image.input_tokens,
                output_tokens: image.output_tokens,
                cleanup: image.cleanup.err().map(|failure| failure.cause),
            })
        })
    }
}

/// Separator before folded negative terms when appended to a Codex CLI text prompt.
const CODEX_AVOID_PREFIX: &str = "\n\nAvoid: ";

/// Builds the Codex CLI prompt from `request`, folding any non-empty `request.negative` terms
/// into a concise `"Avoid: <terms>."` suffix when not already present in an avoid/negative
/// clause, while staying within `oneshot::MAXIMUM_PROMPT_CHARS`.
pub(in crate::imagegen) fn codex_prompt(request: &BackendRequest) -> String {
    codex_prompt_within(request, oneshot::MAXIMUM_PROMPT_CHARS)
}

/// Pure helper for [`codex_prompt`] parameterized by `maximum_chars` for boundary checks.
pub(in crate::imagegen) fn codex_prompt_within(
    request: &BackendRequest,
    maximum_chars: usize,
) -> String {
    let Some(raw_negative) = request.negative.as_deref() else {
        return request.text.clone();
    };
    let existing = existing_avoid_terms(&request.text);
    let mut missing = Vec::new();
    let mut seen = Vec::new();
    for part in raw_negative.split(',') {
        let term = part.trim().trim_end_matches('.').trim();
        if term.is_empty() {
            continue;
        }
        let lower = term.to_ascii_lowercase();
        if existing.iter().any(|present| present == &lower)
            || seen.iter().any(|prior| prior == &lower)
        {
            continue;
        }
        seen.push(lower);
        missing.push(term);
    }
    if missing.is_empty() {
        return request.text.clone();
    }
    let base = request.text.trim_end();
    let prefix = if base.is_empty() {
        "Avoid: "
    } else {
        CODEX_AVOID_PREFIX
    };
    let base_chars = base.chars().count();
    let overhead = prefix.chars().count() + 1;
    let Some(term_budget) = maximum_chars.checked_sub(base_chars.saturating_add(overhead)) else {
        return request.text.clone();
    };
    if term_budget == 0 {
        return request.text.clone();
    }
    let mut fitted = String::new();
    let mut fitted_chars = 0_usize;
    for term in missing {
        let sep_chars = if fitted.is_empty() { 0 } else { 2 };
        let term_chars = term.chars().count();
        if fitted_chars + sep_chars + term_chars > term_budget {
            break;
        }
        if !fitted.is_empty() {
            fitted.push_str(", ");
        }
        fitted.push_str(term);
        fitted_chars += sep_chars + term_chars;
    }
    if fitted.is_empty() {
        return request.text.clone();
    }
    format!("{base}{prefix}{fitted}.")
}

/// Collects lowercased comma-separated terms already present under `"Avoid:"` or `"Never show:"`
/// clauses in `text` so `codex_prompt` does not duplicate existing negative directives.
fn existing_avoid_terms(text: &str) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let mut terms = Vec::new();
    for marker in ["avoid:", "never show:"] {
        for (index, _) in lower.match_indices(marker) {
            let after = &lower[index + marker.len()..];
            let line = after.split('\n').next().unwrap_or(after);
            let clause = line.split(". ").next().unwrap_or(line);
            for part in clause.split(',') {
                let term = part.trim().trim_end_matches('.').trim();
                if !term.is_empty() {
                    terms.push(term.to_owned());
                }
            }
        }
    }
    terms
}

pub(super) fn backend_error(error: OneShotError) -> BackendError {
    match error {
        OneShotError::Timeout => BackendError::Timeout,
        OneShotError::Interrupted { detail } => BackendError::LostOutput { detail },
        OneShotError::UsageLimited => BackendError::UsageLimited,
        OneShotError::ModerationBlocked => BackendError::ModerationBlocked,
        OneShotError::Transport { kind } => BackendError::ExecutableNotStartable { kind },
        OneShotError::Refused { detail } => BackendError::Refused { detail },
        OneShotError::InvalidConfig(detail) | OneShotError::InvalidRequest(detail) => {
            BackendError::Unaccepted {
                detail: detail.to_owned(),
            }
        }
        OneShotError::Unreadable { kind } => BackendError::Unreadable { kind },
        OneShotError::Internal => BackendError::Internal,
    }
}
