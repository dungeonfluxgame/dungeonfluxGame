//! The backends of the picture generator: the trait the service calls, the real Codex CLI backend
//! (through the image service's one-shot door in `df-imagery`), the owner's local Forge studio
//! (Qwen Image 2.1, `DF_IMAGERY_BACKEND=forge`) and the backend that says it is not switched on,
//! with the typed reasons a backend gives no picture.
//!
//! A backend is async: the service awaits it on the job's task, under the deadline and a grace
//! period, and the Codex backend looks at its files on the blocking pool. Every precondition is
//! checked before a job starts and names what to do: the executable on `PATH`, a Codex home that is
//! signed in (its login file is only looked for, never opened), no `config.toml` in that home, and
//! a scratch folder outside any git repository and any folder with an `AGENTS.md`.
//!
//! The Codex child inherits this process's environment, so the signed-in home is `CODEX_HOME` in
//! the environment `df-table serve` was started with: it is never guessed from the user's own
//! Codex folder.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use df_imagery::oneshot::{self, OneShotConfig, OneShotError, OneShotRequest};
use df_providers::{
    FORGE_IMAGE_MAXIMUM_DESCRIPTION_CHARACTERS, FORGE_IMAGE_MAXIMUM_NEGATIVE_CHARACTERS,
    FORGE_IMAGE_MAXIMUM_SIDE_PX, FORGE_IMAGE_NEGATIVE_GUIDANCE, FORGE_IMAGE_SIDE_STEP_PX,
    ForgeCause, ForgeClient, ForgeEngine, ForgeError, ForgeJobKind, ForgeMedia, ForgePriority,
    IMAGE_EDIT_MAXIMUM_PROMPT_CHARACTERS, NativeHttpCause, OPENAI_IMAGE_BACKEND,
    OPENAI_IMAGE_DEFAULT_BASE_URL, OPENAI_IMAGE_DEFAULT_MODEL, OpenAiImageCause, OpenAiImageClient,
    OpenAiImageConfig, OpenAiImageError, OpenAiImageInput, OpenAiImageRequest,
};

use super::limits::{CODEX_MAXIMUM_PICTURES, MAXIMUM_PICTURES};
use super::model::{BackendRequest, GeneratedImage, InferenceSteps, PictureSize, Priority};
use super::request::BackendSwitch;
use crate::forge::{FORGE_BACKEND, ForgeSetupError, client_from_environment, client_with};
use crate::io_cause::IoCause;

/// The login file a signed-in Codex home holds. Its presence is checked; it is never read.
const LOGIN_FILE: &str = "auth.json";
/// A Codex home with this file is not the dedicated, config-free one the service expects.
const CONFIG_FILE: &str = "config.toml";

// The environment variables the real backend reads. They match the runbook's names.

/// `live` with `BACKEND_VARIABLE` set to `codex-cli` or `forge` switches generation on.
pub const MODE_VARIABLE: &str = "DF_IMAGERY_MODE";
pub const BACKEND_VARIABLE: &str = "DF_IMAGERY_BACKEND";
/// An absolute path of the Codex executable; unset looks for it on `PATH`.
pub const EXECUTABLE_VARIABLE: &str = "DF_IMAGERY_CODEX_EXECUTABLE";
/// The folder each attempt gets a scratch folder in.
pub const WORK_DIRECTORY_VARIABLE: &str = "DF_IMAGERY_CODEX_WORKDIR";
pub const AGENT_MODEL_VARIABLE: &str = "DF_IMAGEGEN_AGENT_MODEL";
/// Extra space-separated CLI arguments passed before `codex app-server`
/// (mirrors `DF_TEXT_CODEX_ARGS`).
pub const EXTRA_ARGUMENTS_VARIABLE: &str = "DF_IMAGERY_CODEX_ARGS";
/// Reasoning effort override for Codex CLI image turns (default `"low"`).
pub const REASONING_EFFORT_VARIABLE: &str = "DF_IMAGERY_CODEX_EFFORT";
/// The dedicated, signed-in Codex home the Codex child runs with.
pub const CODEX_HOME_VARIABLE: &str = "CODEX_HOME";
/// Optional OpenAI image model override (default `gpt-image-1`).
pub const OPENAI_MODEL_VARIABLE: &str = "DF_IMAGERY_OPENAI_MODEL";
/// Optional OpenAI Images API base URL override (default `https://api.openai.com/v1`).
pub const OPENAI_BASE_URL_VARIABLE: &str = "DF_IMAGERY_OPENAI_BASE_URL";
/// Environment variables holding an OpenAI API key for `DF_IMAGERY_BACKEND=openai`.
const OPENAI_KEY_VARIABLES: [&str; 2] = ["DF_OPENAI_API_KEY", "OPENAI_API_KEY"];
/// Environment variable explicitly requiring live image generation before hero lock-in or
/// game start.
pub const REQUIRE_IMAGEGEN_VARIABLE: &str = "DF_REQUIRE_IMAGEGEN";
/// Environment variable explicitly allowing hero lock-in and game start without live image
/// generation (for headless/CI tests).
pub const ALLOW_NO_IMAGEGEN_VARIABLE: &str = "DF_ALLOW_NO_IMAGEGEN";
/// Refusal message returned when live play requires image generation that is disabled/unavailable.
pub const IMAGEGEN_UNAVAILABLE_MESSAGE: &str =
    "Image generation is unavailable at this table; live play requires hero and scene artwork.";
/// Player-facing message when the session compute pool cannot cover a paid look/image call.
pub const IMAGEGEN_INSUFFICIENT_POOL_MESSAGE: &str =
    "The session compute pool is empty — add credit in the lobby to continue.";
/// Player-facing message when the upstream image provider declines a prompt for safety/moderation.
pub const IMAGEGEN_MODERATION_REFUSED_MESSAGE: &str =
    "The image service declined that description — adjust your wording and try again.";

/// Whether live play requires an active image generator on this host.
pub(crate) fn imagegen_required() -> bool {
    let require_env = crate::environment::text(REQUIRE_IMAGEGEN_VARIABLE);
    let allow_none_env = crate::environment::text(ALLOW_NO_IMAGEGEN_VARIABLE);
    imagegen_required_for(
        require_env.as_deref(),
        allow_none_env.as_deref(),
        cfg!(not(feature = "dev-surfaces")),
    )
}

/// Pure policy check for [`imagegen_required`]: explicit `DF_ALLOW_NO_IMAGEGEN=true|1` overrides,
/// then explicit `DF_REQUIRE_IMAGEGEN=true|1`, otherwise production builds (`!dev-surfaces`) fail
/// closed while dev builds default to off so local/unit tests stay unblocked.
pub(crate) fn imagegen_required_for(
    require_env: Option<&str>,
    allow_none_env: Option<&str>,
    production_build: bool,
) -> bool {
    if matches!(allow_none_env, Some("true" | "1")) {
        return false;
    }
    if matches!(require_env, Some("true" | "1")) {
        return true;
    }
    production_build
}

/// The value of `MODE_VARIABLE` that switches generation on.
const LIVE_MODE: &str = "live";

/// Why a backend gave no picture. Each case says what to do about it.
///
/// `kind` and `detail` of the variants that come from `df_imagery::oneshot` are that crate's own
/// text (`OneShotError` carries text there). On the wire it is tagged `"cause"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cause", rename_all = "snake_case")]
pub enum BackendError {
    /// The host was not started with the switches that turn picture generation on.
    NotSwitchedOn,
    /// The named Codex executable is not an absolute path of a file.
    ExecutableNotAFile { path: PathBuf },
    /// No Codex executable is on `PATH`.
    ExecutableNotOnPath,
    /// The Codex executable could not be started.
    ExecutableNotStartable { kind: String },
    /// No Codex home is set.
    NoCodexHome,
    /// The Codex home has no login file.
    NoLogin { home: PathBuf },
    /// The Codex home has a `config.toml`, so it is not the dedicated home.
    HomeHasConfig { home: PathBuf },
    /// The scratch folder is not absolute.
    WorkRootNotAbsolute { path: PathBuf },
    /// The scratch folder cannot be made. (`cause` is the variant's tag, so the file system's
    /// cause is `io_cause`.)
    WorkRootUnmakeable { path: PathBuf, io_cause: IoCause },
    /// The scratch folder is inside `folder`, a git repository or a folder with an `AGENTS.md`.
    WorkRootUnfit { path: PathBuf, folder: PathBuf },
    /// The image service's door refused the configuration or the request before any work.
    Unaccepted { detail: String },
    /// The deadline ended the attempt.
    Timeout,
    /// The attempt was interrupted after work may have started.
    Interrupted,
    /// The attempt ended with lost or interrupted output carrying a sanitized diagnostic reason.
    LostOutput { detail: String },
    /// The account's usage limit stopped it.
    UsageLimited,
    /// The session compute pool did not have enough balance to admit the image job.
    InsufficientPool {
        balance_micro_usd: u64,
        required_micro_usd: u64,
    },
    /// The upstream image provider declined the prompt under its content/safety moderation policy.
    ModerationBlocked,
    /// The service refused or failed the request.
    Refused { detail: String },
    /// The text sent, or the negative prompt beside it, is longer than the backend takes:
    /// `characters` counted as the backend counts them. Nothing was sent.
    TextTooLong { characters: usize, maximum: usize },
    /// The Forge studio gave no picture; `detail` is the closed key of its cause, then Forge's own
    /// reason after a colon when it refused the request with one.
    ForgeFailed { detail: String },
    /// The delivered picture could not be read back.
    Unreadable { kind: String },
    /// The image backend failed inside the host.
    Internal,
}

impl BackendError {
    /// The serde name of the variant.
    pub fn key(&self) -> &'static str {
        match self {
            Self::NotSwitchedOn => "not_switched_on",
            Self::ExecutableNotAFile { .. } => "executable_not_a_file",
            Self::ExecutableNotOnPath => "executable_not_on_path",
            Self::ExecutableNotStartable { .. } => "executable_not_startable",
            Self::NoCodexHome => "no_codex_home",
            Self::NoLogin { .. } => "no_login",
            Self::HomeHasConfig { .. } => "home_has_config",
            Self::WorkRootNotAbsolute { .. } => "work_root_not_absolute",
            Self::WorkRootUnmakeable { .. } => "work_root_unmakeable",
            Self::WorkRootUnfit { .. } => "work_root_unfit",
            Self::Unaccepted { .. } => "unaccepted",
            Self::Timeout => "timeout",
            Self::Interrupted => "interrupted",
            Self::LostOutput { .. } => "lost_output",
            Self::UsageLimited => "usage_limited",
            Self::InsufficientPool { .. } => "insufficient_pool",
            Self::ModerationBlocked => "moderation_blocked",
            Self::Refused { .. } => "refused",
            Self::TextTooLong { .. } => "text_too_long",
            Self::ForgeFailed { .. } => "forge_failed",
            Self::Unreadable { .. } => "unreadable",
            Self::Internal => "internal",
        }
    }

    /// The status a refusal for this reason is answered with: a backend that is not set up is a
    /// 503, a text the backend cannot take a 400, a deadline a 504, a failure of the service a 502
    /// and a failure inside the host a 500.
    pub fn status(&self) -> StatusCode {
        match self {
            Self::NotSwitchedOn
            | Self::ExecutableNotAFile { .. }
            | Self::ExecutableNotOnPath
            | Self::ExecutableNotStartable { .. }
            | Self::NoCodexHome
            | Self::NoLogin { .. }
            | Self::HomeHasConfig { .. }
            | Self::WorkRootNotAbsolute { .. }
            | Self::WorkRootUnmakeable { .. }
            | Self::WorkRootUnfit { .. }
            | Self::Unaccepted { .. }
            | Self::UsageLimited => StatusCode::SERVICE_UNAVAILABLE,
            Self::InsufficientPool { .. } => StatusCode::PAYMENT_REQUIRED,
            Self::ModerationBlocked => StatusCode::UNPROCESSABLE_ENTITY,
            Self::TextTooLong { .. } => StatusCode::BAD_REQUEST,
            Self::Timeout => StatusCode::GATEWAY_TIMEOUT,
            Self::Interrupted
            | Self::LostOutput { .. }
            | Self::Refused { .. }
            | Self::ForgeFailed { .. } => StatusCode::BAD_GATEWAY,
            Self::Unreadable { .. } | Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSwitchedOn => write!(
                formatter,
                concat!(
                    "picture generation is not switched on: start `df-table serve` with {}={} ",
                    "and {}=codex-cli (and {}=<signed-in home>) or forge"
                ),
                MODE_VARIABLE, LIVE_MODE, BACKEND_VARIABLE, CODEX_HOME_VARIABLE
            ),
            Self::ExecutableNotAFile { path } => write!(
                formatter,
                concat!(
                    "{} is not a file; set {} to the absolute path of codex.exe or unset it to ",
                    "find codex on PATH"
                ),
                path.display(),
                EXECUTABLE_VARIABLE
            ),
            Self::ExecutableNotOnPath => write!(
                formatter,
                concat!(
                    "the codex executable is not on PATH; install the Codex CLI or set {} to its ",
                    "absolute path"
                ),
                EXECUTABLE_VARIABLE
            ),
            Self::ExecutableNotStartable { kind } => write!(
                formatter,
                concat!(
                    "the codex executable could not be started ({}); check the path and that ",
                    "the file runs"
                ),
                kind
            ),
            Self::NoCodexHome => write!(
                formatter,
                concat!(
                    "no Codex home is set: start `df-table serve` with {}=<the dedicated ",
                    "signed-in folder> in its environment"
                ),
                CODEX_HOME_VARIABLE
            ),
            Self::NoLogin { home } => write!(
                formatter,
                concat!(
                    "the Codex home {} has no login: sign in once with `{}={} codex login` in a ",
                    "terminal, then try again"
                ),
                home.display(),
                CODEX_HOME_VARIABLE,
                home.display()
            ),
            Self::HomeHasConfig { home } => write!(
                formatter,
                concat!(
                    "the Codex home {} has a {}; the image service expects a dedicated home ",
                    "with none"
                ),
                home.display(),
                CONFIG_FILE
            ),
            Self::WorkRootNotAbsolute { path } => write!(
                formatter,
                "{} must be an absolute folder, not {}",
                WORK_DIRECTORY_VARIABLE,
                path.display()
            ),
            Self::WorkRootUnmakeable { path, io_cause } => write!(
                formatter,
                "the scratch folder {} cannot be made: {io_cause}",
                path.display()
            ),
            Self::WorkRootUnfit { path, folder } => write!(
                formatter,
                concat!(
                    "the scratch folder {} is inside {}, which is a git repository or holds an ",
                    "AGENTS.md; set {} to a folder outside any repository"
                ),
                path.display(),
                folder.display(),
                WORK_DIRECTORY_VARIABLE
            ),
            Self::Unaccepted { detail } => {
                write!(
                    formatter,
                    "the image service did not accept the call: {detail}"
                )
            }
            Self::Timeout => formatter.write_str(concat!(
                "the generation did not finish before its deadline; the provider may still have ",
                "done the work, and nothing was retried"
            )),
            Self::Interrupted => formatter.write_str(
                "the generation was interrupted after work may have started; nothing was retried",
            ),
            Self::LostOutput { detail } => write!(
                formatter,
                "the generation was interrupted after work may have started ({detail}); \
                 nothing was retried"
            ),
            Self::UsageLimited => formatter.write_str(concat!(
                "the Codex account's usage limit stopped the generation; try again when the ",
                "limit resets"
            )),
            Self::InsufficientPool { .. } => {
                formatter.write_str(IMAGEGEN_INSUFFICIENT_POOL_MESSAGE)
            }
            Self::ModerationBlocked => formatter.write_str(IMAGEGEN_MODERATION_REFUSED_MESSAGE),
            Self::Refused { detail } => write!(
                formatter,
                concat!(
                    "the image service refused or failed the request ({}); if the login expired, ",
                    "sign in again with `{}=<home> codex login`"
                ),
                detail, CODEX_HOME_VARIABLE
            ),
            Self::TextTooLong {
                characters,
                maximum,
            } => write!(
                formatter,
                concat!(
                    "the picture's text is {} characters and the image backend takes at most {}; ",
                    "nothing was sent"
                ),
                characters, maximum
            ),
            Self::ForgeFailed { detail } => write!(
                formatter,
                "the forge studio gave no picture ({detail}); its queue and engine say why"
            ),
            Self::Unreadable { kind } => {
                write!(
                    formatter,
                    "the delivered picture could not be read ({kind})"
                )
            }
            Self::Internal => formatter.write_str("the image backend failed inside the host"),
        }
    }
}

impl std::error::Error for BackendError {}

/// What a runtime switch set on a backend beyond its limits: the size and steps of every picture
/// it makes, in place of the request's shape and the supplier's own steps. Only the Forge backend
/// takes either; nothing set is the default of every backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BackendTuning {
    /// The width and height of every picture, whatever shape the request had.
    pub size: Option<PictureSize>,
    /// The `num_inference_steps` of every picture.
    pub steps: Option<InferenceSteps>,
}

impl fmt::Display for BackendTuning {
    /// ` size=512x512 steps=20` for what is set, nothing for what is not: an audit line's tail.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(size) = self.size {
            write!(formatter, " size={size}")?;
        }
        if let Some(steps) = self.steps {
            write!(formatter, " steps={steps}")?;
        }
        Ok(())
    }
}

/// What one backend takes, so a request is fitted to it before it is sent: callers read it (the
/// services report carries it) to size what they ask for, and the service checks every request
/// against it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendLimits {
    /// Most characters of the text sent (`ImageRequest::sent_text`), counted in UTF-16 code units;
    /// none when the backend's bound is the request's own (`MAXIMUM_SENT_TEXT_CHARS`).
    pub maximum_text_characters: Option<usize>,
    /// Most characters of a negative prompt, when the backend takes what a picture must not show
    /// apart from its text; none when those words go into the text.
    pub maximum_negative_characters: Option<usize>,
    /// Most pictures one request attaches: the picture to edit and the references together.
    pub maximum_pictures: usize,
}

impl BackendLimits {
    /// The request's own bounds, for a backend that has none narrower.
    pub const REQUEST: Self = Self {
        maximum_text_characters: None,
        maximum_negative_characters: None,
        maximum_pictures: MAXIMUM_PICTURES,
    };

    /// Whether the backend takes `text`, the whole text a request sends.
    pub fn check_text(&self, text: &str) -> Result<(), BackendError> {
        within(text, self.maximum_text_characters)
    }

    /// Whether the backend takes `negative` as its negative prompt.
    pub fn check_negative(&self, negative: &str) -> Result<(), BackendError> {
        within(negative, self.maximum_negative_characters)
    }
}

/// `text` against `maximum`, counted in UTF-16 code units as the Forge studio counts them.
fn within(text: &str, maximum: Option<usize>) -> Result<(), BackendError> {
    let Some(maximum) = maximum else {
        return Ok(());
    };
    let characters = text.encode_utf16().count();
    if characters > maximum {
        return Err(BackendError::TextTooLong {
            characters,
            maximum,
        });
    }
    Ok(())
}

/// Something that turns a request into a picture.
pub trait ImageBackend: Send + Sync {
    /// The name recorded in provenance and audit lines.
    fn name(&self) -> &'static str;

    /// The specific model identifier recorded in spend ledgers (defaults to [`Self::name`]).
    fn model_name(&self) -> &str {
        self.name()
    }

    /// Looks at every precondition without starting any work.
    fn check(&self) -> Result<(), BackendError>;

    /// Whether the backend makes pictures at all; a host that was not told to generate pictures
    /// does not, and the look studio then lets a hero lock in without one.
    fn generates(&self) -> bool {
        true
    }

    /// What the backend takes.
    fn limits(&self) -> BackendLimits {
        BackendLimits::REQUEST
    }

    /// What a runtime switch set beyond the limits; nothing for a backend that takes none.
    fn tuning(&self) -> BackendTuning {
        BackendTuning::default()
    }

    /// Whether the backend was given a Codex home. Only a Codex backend has one.
    fn codex_home_set(&self) -> bool {
        false
    }

    /// Makes one picture within `deadline`. It may take minutes; dropping it stops the attempt.
    fn generate<'a>(
        &'a self,
        request: &'a BackendRequest,
        deadline: Duration,
    ) -> BoxFuture<'a, Result<GeneratedImage, BackendError>>;
}

/// The backend of a host that was not told to generate pictures.
#[derive(Debug, Clone, Copy)]
pub struct SwitchedOff;

impl ImageBackend for SwitchedOff {
    fn name(&self) -> &'static str {
        "none"
    }

    fn check(&self) -> Result<(), BackendError> {
        Err(BackendError::NotSwitchedOn)
    }

    fn generates(&self) -> bool {
        false
    }

    fn generate<'a>(
        &'a self,
        _request: &'a BackendRequest,
        _deadline: Duration,
    ) -> BoxFuture<'a, Result<GeneratedImage, BackendError>> {
        Box::pin(std::future::ready(Err(BackendError::NotSwitchedOn)))
    }
}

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
    fn one_shot_config(&self, deadline: Duration) -> Result<OneShotConfig, BackendError> {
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
pub(super) fn codex_prompt(request: &BackendRequest) -> String {
    codex_prompt_within(request, oneshot::MAXIMUM_PROMPT_CHARS)
}

/// Pure helper for [`codex_prompt`] parameterized by `maximum_chars` for boundary checks.
pub(super) fn codex_prompt_within(request: &BackendRequest, maximum_chars: usize) -> String {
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

fn backend_error(error: OneShotError) -> BackendError {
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

/// Whether standalone env credentials with an OpenAI API key should default live image generation
/// to OpenAI when `DF_IMAGERY_MODE` is unset. Explicit `DF_IMAGERY_MODE=off` (or any non-live
/// mode) still disables image generation.
pub(crate) fn should_default_openai_backend(
    mode: Option<&str>,
    backend: Option<&str>,
    env_credentials: bool,
    has_openai_key: bool,
) -> bool {
    mode.is_none()
        && matches!(backend, None | Some(OPENAI_IMAGE_BACKEND))
        && env_credentials
        && has_openai_key
}

/// The backend this process's environment asks for: with `DF_IMAGERY_MODE=live`, the Codex
/// backend for `DF_IMAGERY_BACKEND=codex-cli`, the Forge backend for `forge`, or OpenAI for
/// `openai`. When `DF_IMAGERY_MODE` is unset and standalone env credentials are enabled with an
/// OpenAI key, defaults to OpenAI; otherwise one that says it is not switched on.
pub fn backend_from_environment() -> Box<dyn ImageBackend> {
    let mode = crate::environment::text(MODE_VARIABLE);
    let backend = crate::environment::text(BACKEND_VARIABLE);
    #[cfg(feature = "dev-surfaces")]
    if backend.as_deref() == Some(crate::fixture_host::BACKEND_NAME)
        && crate::fixture_host::installed().is_some()
    {
        return Box::new(crate::fixture_host::image::FixtureImages);
    }
    if mode.as_deref() == Some(LIVE_MODE) && backend.as_deref() == Some(FORGE_BACKEND) {
        return Box::new(ForgeImageBackend::new(client_from_environment()));
    }
    if mode.as_deref() == Some(LIVE_MODE) && backend.as_deref() == Some(OPENAI_IMAGE_BACKEND) {
        return Box::new(OpenAiImageBackend::from_environment());
    }
    if should_default_openai_backend(
        mode.as_deref(),
        backend.as_deref(),
        crate::credentials::env_credentials_enabled(),
        crate::environment::first_text(&OPENAI_KEY_VARIABLES).is_some(),
    ) {
        return Box::new(OpenAiImageBackend::from_environment());
    }
    if mode.as_deref() == Some(LIVE_MODE) && backend.as_deref() == Some(oneshot::BACKEND_NAME) {
        return Box::new(CodexBackend::from_process_environment());
    }
    backend_for(
        mode.as_deref(),
        backend.as_deref(),
        CodexSettings::from_process_environment(),
    )
}

/// The backend `switch` asks for, built from what the host was started with (and, for Forge, the
/// switch's own address and project when given). It is not checked here: the generator checks it
/// before it switches.
pub fn backend_of(switch: &BackendSwitch) -> Arc<dyn ImageBackend> {
    match switch {
        BackendSwitch::CodexCli {} => Arc::new(CodexBackend::from_process_environment()),
        BackendSwitch::Forge {
            url,
            project,
            size,
            steps,
        } => Arc::new(
            ForgeImageBackend::new(client_with(url.as_deref(), project.as_deref())).with_tuning(
                BackendTuning {
                    size: *size,
                    steps: *steps,
                },
            ),
        ),
        BackendSwitch::OpenAi {
            model,
            base_url,
            size,
        } => Arc::new(
            OpenAiImageBackend::with_overrides(model.as_deref(), base_url.as_deref()).with_tuning(
                BackendTuning {
                    size: *size,
                    steps: None,
                },
            ),
        ),
    }
}

/// The Forge backend: Qwen Image 2.1 in the owner's local studio, one queued render per picture.
/// A base picture to edit is staged as the render's first reference and the references after it,
/// in order (Forge takes up to 10; the host attaches up to `MAXIMUM_PICTURES`). What the picture
/// must not show is the render's negative prompt. Forge takes sides in steps of
/// 32 pixels, so the requested size is rounded to the nearest it takes; the picture's own size is
/// what is reported. It never retries: a render Forge reports interrupted stays for Forge's
/// Recovery panel.
pub struct ForgeImageBackend {
    client: Result<ForgeClient, ForgeSetupError>,
    tuning: BackendTuning,
}

impl ForgeImageBackend {
    pub fn new(client: Result<ForgeClient, ForgeSetupError>) -> Self {
        Self {
            client,
            tuning: BackendTuning::default(),
        }
    }

    /// The backend with a size and steps that replace the request's shape and Forge's default.
    #[must_use]
    pub fn with_tuning(mut self, tuning: BackendTuning) -> Self {
        self.tuning = tuning;
        self
    }

    fn client(&self) -> Result<&ForgeClient, BackendError> {
        self.client
            .as_ref()
            .map_err(|error| BackendError::Unaccepted {
                detail: error.to_string(),
            })
    }
}

impl ImageBackend for ForgeImageBackend {
    fn name(&self) -> &'static str {
        FORGE_BACKEND
    }

    fn check(&self) -> Result<(), BackendError> {
        self.client().map(|_| ())
    }

    fn tuning(&self) -> BackendTuning {
        self.tuning
    }

    /// Forge's bounds on an image job's description and negative prompt, and the pictures the host
    /// attaches.
    fn limits(&self) -> BackendLimits {
        BackendLimits {
            maximum_text_characters: Some(FORGE_IMAGE_MAXIMUM_DESCRIPTION_CHARACTERS),
            maximum_negative_characters: Some(FORGE_IMAGE_MAXIMUM_NEGATIVE_CHARACTERS),
            maximum_pictures: MAXIMUM_PICTURES,
        }
    }

    fn generate<'a>(
        &'a self,
        request: &'a BackendRequest,
        deadline: Duration,
    ) -> BoxFuture<'a, Result<GeneratedImage, BackendError>> {
        Box::pin(async move {
            let client = self.client()?;
            let limits = self.limits();
            limits.check_text(&request.text)?;
            if let Some(negative) = &request.negative {
                limits.check_negative(negative)?;
            }
            let started = tokio::time::Instant::now();
            let until = started + deadline;
            client
                .prepare(ForgeEngine::Images, until)
                .await
                .map_err(forge_error)?;
            let mut references = Vec::with_capacity(request.references.len() + 1);
            for picture in request.base.iter().chain(&request.references) {
                let staged = client
                    .stage_reference(picture, until)
                    .await
                    .map_err(forge_error)?;
                references.push(staged.as_str().to_owned());
            }
            let body = forge_image_job(request, &references, self.tuning);
            // An emergency picture (a declared action) is put first in Forge's waiting line.
            let urgency = match request.priority {
                Priority::Normal => ForgePriority::Normal,
                Priority::Emergency => ForgePriority::Emergency,
            };
            let render = client
                .render_with(ForgeJobKind::Images, body, until, urgency)
                .await
                .map_err(forge_error)?;
            let bytes = client
                .asset(&render.output, ForgeMedia::Png, until)
                .await
                .map_err(forge_error)?;
            let (width_px, height_px) = png_size(&bytes).ok_or(BackendError::Unreadable {
                kind: "png_header".to_owned(),
            })?;
            Ok(GeneratedImage {
                sha256_hex: df_imagery::oneshot_segment::picture_sha256(&bytes),
                bytes,
                mime: "image/png".to_owned(),
                width_px,
                height_px,
                duration: started.elapsed(),
                input_tokens: None,
                output_tokens: None,
                cleanup: None,
            })
        })
    }
}

/// The body of Forge's image job for `request` with its staged `references`. A negative prompt
/// goes with the guidance that makes Forge apply it (`FORGE_IMAGE_NEGATIVE_GUIDANCE`); Forge
/// refuses either without the other. A `tuning` size replaces the request's own, and its steps
/// are sent as `num_inference_steps`; without them Forge's own default steps apply.
pub(super) fn forge_image_job(
    request: &BackendRequest,
    references: &[String],
    tuning: BackendTuning,
) -> Value {
    let (width_px, height_px) = tuning
        .size
        .map_or((request.width_px, request.height_px), |size| {
            (size.width_px(), size.height_px())
        });
    let mut body = serde_json::json!({
        "prompt": request.text,
        "width": forge_side(width_px),
        "height": forge_side(height_px),
        "references": references,
    });
    if let Some(steps) = tuning.steps {
        body["num_inference_steps"] = Value::from(steps.get());
    }
    if let Some(negative) = &request.negative {
        body["negative_prompt"] = Value::from(negative.as_str());
        body["true_cfg_scale"] = Value::from(FORGE_IMAGE_NEGATIVE_GUIDANCE);
    }
    body
}

/// `side` rounded to the nearest side Forge takes.
fn forge_side(side: u32) -> u32 {
    let step = FORGE_IMAGE_SIDE_STEP_PX;
    (side.saturating_add(step / 2) / step * step).clamp(step, FORGE_IMAGE_MAXIMUM_SIDE_PX)
}

/// The width and height a PNG's header gives, or `None` for bytes that are not a PNG.
fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") || png.get(12..16)? != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(png.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(png.get(20..24)?.try_into().ok()?);
    Some((width, height))
}

/// The backend error of a Forge failure.
fn forge_error(error: ForgeError) -> BackendError {
    match error.cause {
        ForgeCause::Deadline | ForgeCause::Transport(NativeHttpCause::Deadline) => {
            BackendError::Timeout
        }
        ForgeCause::JobInterrupted => BackendError::Interrupted,
        ForgeCause::InvalidConfiguration | ForgeCause::InvalidRequest => BackendError::Unaccepted {
            detail: error.to_string(),
        },
        ForgeCause::Malformed => BackendError::Unreadable {
            kind: error.cause.key().to_owned(),
        },
        cause => BackendError::ForgeFailed {
            detail: match error.reason {
                Some(reason) => format!("{}: {reason}", cause.key()),
                None => cause.key().to_owned(),
            },
        },
    }
}

/// OpenAI / ChatGPT Images API backend (`DF_IMAGERY_BACKEND=openai`, default `gpt-image-1`).
/// Uses `/images/generations` when no base/reference pictures are attached, and `/images/edits`
/// (multipart `image[]`) when editing a base pose or conditioning on references.
pub struct OpenAiImageBackend {
    client: Result<OpenAiImageClient, OpenAiImageError>,
    tuning: BackendTuning,
}

impl OpenAiImageBackend {
    /// Builds from the process's installed credentials (or dev `OPENAI_API_KEY`) and optional
    /// `DF_IMAGERY_OPENAI_MODEL` / `DF_IMAGERY_OPENAI_BASE_URL` overrides.
    pub fn from_environment() -> Self {
        Self::with_overrides(None, None)
    }

    /// Builds with explicit optional `model` and `base_url` overrides.
    pub fn with_overrides(model: Option<&str>, base_url: Option<&str>) -> Self {
        let model = model
            .map(str::to_owned)
            .or_else(|| crate::environment::text(OPENAI_MODEL_VARIABLE))
            .unwrap_or_else(|| OPENAI_IMAGE_DEFAULT_MODEL.to_owned());
        let base_url = base_url
            .map(str::to_owned)
            .or_else(|| crate::environment::text(OPENAI_BASE_URL_VARIABLE))
            .unwrap_or_else(|| OPENAI_IMAGE_DEFAULT_BASE_URL.to_owned());
        let api_key = openai_image_key();
        let client = match api_key {
            Some(key) => {
                OpenAiImageConfig::new(key.as_str(), model, base_url).map(OpenAiImageClient::new)
            }
            None => Err(OpenAiImageError::new(
                OpenAiImageCause::InvalidConfig,
                "no OpenAI image API key configured (set OPENAI_API_KEY or install Image key)",
            )),
        };
        Self {
            client,
            tuning: BackendTuning::default(),
        }
    }

    /// Builds directly around a validated [`OpenAiImageClient`] (useful for tests).
    pub fn new(client: OpenAiImageClient) -> Self {
        Self {
            client: Ok(client),
            tuning: BackendTuning::default(),
        }
    }

    #[must_use]
    pub fn with_tuning(mut self, tuning: BackendTuning) -> Self {
        self.tuning = tuning;
        self
    }

    fn client(&self) -> Result<&OpenAiImageClient, BackendError> {
        self.client
            .as_ref()
            .map_err(|error| BackendError::Unaccepted {
                detail: error.to_string(),
            })
    }
}

fn openai_image_key() -> Option<zeroize::Zeroizing<String>> {
    use df_campaign::table_link::descriptor::ProviderCapability;
    if (cfg!(feature = "dev-surfaces") || crate::credentials::env_credentials_enabled())
        && let Some(key) = crate::environment::first_text(&OPENAI_KEY_VARIABLES)
    {
        return Some(zeroize::Zeroizing::new(key));
    }
    crate::credentials::key(ProviderCapability::Image)
}

/// Maps requested dimensions to the closest `gpt-image-1` supported size string.
fn openai_size(width_px: u32, height_px: u32) -> &'static str {
    if width_px > height_px {
        "1536x1024"
    } else if height_px > width_px {
        "1024x1536"
    } else {
        "1024x1024"
    }
}

/// Whether an OpenAI Images API error response is a provider safety/moderation refusal.
fn is_openai_moderation_error(status: u16, detail: &str) -> bool {
    if status != StatusCode::BAD_REQUEST.as_u16() {
        return false;
    }
    let lower = detail.to_ascii_lowercase();
    [
        "content_policy_violation",
        "moderation_blocked",
        "safety system",
        "safety policy",
        "safety filter",
        "content policy",
        "usage polic",
        "moderation system",
        "rejected by moderation",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

pub(super) fn openai_error(error: OpenAiImageError) -> BackendError {
    match error.cause {
        OpenAiImageCause::Timeout => BackendError::Timeout,
        OpenAiImageCause::InvalidConfig
        | OpenAiImageCause::BlockedByPolicy
        | OpenAiImageCause::InvalidRequest => BackendError::Unaccepted {
            detail: error.to_string(),
        },
        OpenAiImageCause::Malformed => BackendError::Unreadable {
            kind: error.cause.key().to_owned(),
        },
        OpenAiImageCause::ApiStatus(status)
            if is_openai_moderation_error(status, &error.detail) =>
        {
            BackendError::ModerationBlocked
        }
        OpenAiImageCause::ApiStatus(_) | OpenAiImageCause::Transport => BackendError::ForgeFailed {
            detail: error.to_string(),
        },
    }
}

impl ImageBackend for OpenAiImageBackend {
    fn name(&self) -> &'static str {
        OPENAI_IMAGE_BACKEND
    }

    fn model_name(&self) -> &str {
        self.client
            .as_ref()
            .map_or(OPENAI_IMAGE_BACKEND, |client| client.config().model())
    }

    fn check(&self) -> Result<(), BackendError> {
        self.client().map(|_| ())
    }

    fn tuning(&self) -> BackendTuning {
        self.tuning
    }

    fn limits(&self) -> BackendLimits {
        BackendLimits {
            maximum_text_characters: Some(IMAGE_EDIT_MAXIMUM_PROMPT_CHARACTERS),
            maximum_negative_characters: None,
            maximum_pictures: MAXIMUM_PICTURES,
        }
    }

    fn generate<'a>(
        &'a self,
        request: &'a BackendRequest,
        deadline: Duration,
    ) -> BoxFuture<'a, Result<GeneratedImage, BackendError>> {
        Box::pin(async move {
            let client = self.client()?;
            self.limits().check_text(&request.text)?;
            let started = tokio::time::Instant::now();
            let (width_px, height_px) = self
                .tuning
                .size
                .map_or((request.width_px, request.height_px), |size| {
                    (size.width_px(), size.height_px())
                });
            let mut images = Vec::with_capacity(request.references.len() + 1);
            for (index, bytes) in request.base.iter().chain(&request.references).enumerate() {
                let mime_type = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                    "image/png"
                } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
                    "image/webp"
                } else {
                    "image/jpeg"
                };
                let ext = match mime_type {
                    "image/png" => "png",
                    "image/webp" => "webp",
                    _ => "jpg",
                };
                images.push(OpenAiImageInput {
                    filename: format!("input-{index}.{ext}"),
                    mime_type: mime_type.to_owned(),
                    bytes: bytes.clone(),
                });
            }
            let output = client
                .generate(
                    &OpenAiImageRequest {
                        prompt: request.text.clone(),
                        size: openai_size(width_px, height_px).to_owned(),
                        images,
                    },
                    deadline,
                )
                .await
                .map_err(openai_error)?;
            let (out_w, out_h) = png_size(&output.bytes).ok_or(BackendError::Unreadable {
                kind: "png_header".to_owned(),
            })?;
            Ok(GeneratedImage {
                sha256_hex: df_imagery::oneshot_segment::picture_sha256(&output.bytes),
                bytes: output.bytes,
                mime: output.mime_type,
                width_px: out_w,
                height_px: out_h,
                duration: started.elapsed(),
                input_tokens: output.input_tokens,
                output_tokens: output.output_tokens,
                cleanup: None,
            })
        })
    }
}

/// The backend for the two switches' values and the Codex settings.
pub fn backend_for(
    mode: Option<&str>,
    backend: Option<&str>,
    settings: CodexSettings,
) -> Box<dyn ImageBackend> {
    match (mode, backend) {
        (Some(LIVE_MODE), Some(oneshot::BACKEND_NAME)) => Box::new(CodexBackend::new(settings)),
        _ => Box::new(SwitchedOff),
    }
}

#[cfg(test)]
mod codex_alpha_tests {
    use super::{CodexSettings, backend_for, should_default_openai_backend};

    #[test]
    fn codex_cli_live_mode_passes_preconditions_without_dev_surfaces_and_skips_openai_default() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("codex");
        std::fs::write(&exe, b"#!/bin/sh\n").expect("writes fake codex");
        let home = dir.path().join("codex-home");
        std::fs::create_dir_all(&home).expect("creates codex home");
        std::fs::write(home.join("auth.json"), b"{}").expect("writes auth.json");
        let work_root = dir.path().join("codex-img-work");

        // Explicit `DF_IMAGERY_MODE=live` + `DF_IMAGERY_BACKEND=codex-cli` never defaults to OpenAI
        // even when standalone env credentials and an OpenAI API key are present.
        assert!(!should_default_openai_backend(
            Some("live"),
            Some("codex-cli"),
            true,
            true
        ));

        let backend = backend_for(
            Some("live"),
            Some("codex-cli"),
            CodexSettings {
                executable: Some(exe),
                path_directories: Vec::new(),
                codex_home: Some(home),
                work_root: work_root.clone(),
                agent_model: None,
            },
        );
        assert_eq!(backend.name(), "codex-cli");
        assert!(backend.generates());
        assert!(backend.codex_home_set());
        assert_eq!(backend.check(), Ok(()));
        assert!(work_root.is_dir());
    }

    #[test]
    fn codex_extra_args_effort_and_error_mappings_preserve_diagnostics() {
        use std::time::Duration;

        use df_imagery::oneshot::OneShotError;

        use super::{BackendError, CodexBackend, backend_error, extra_arguments};

        assert_eq!(
            extra_arguments(Some("  -c features.foo=true  --bar ")),
            vec!["-c", "features.foo=true", "--bar"]
        );
        assert!(extra_arguments(None).is_empty());

        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("codex");
        std::fs::write(&exe, b"#!/bin/sh\n").expect("writes fake codex");
        let home = dir.path().join("codex-home");
        std::fs::create_dir_all(&home).expect("creates codex home");
        std::fs::write(home.join("auth.json"), b"{}").expect("writes auth.json");
        let backend = CodexBackend::new(CodexSettings {
            executable: Some(exe),
            path_directories: Vec::new(),
            codex_home: Some(home),
            work_root: dir.path().join("work"),
            agent_model: None,
        })
        .with_extra_args(vec!["-c".to_owned(), "foo=bar".to_owned()])
        .with_reasoning_effort(Some("minimal".to_owned()));
        let cfg = backend
            .one_shot_config(Duration::from_secs(30))
            .expect("config builds");
        assert_eq!(cfg.extra_args, vec!["-c", "foo=bar"]);
        assert_eq!(cfg.reasoning_effort.as_deref(), Some("minimal"));

        assert_eq!(
            backend_error(OneShotError::ModerationBlocked),
            BackendError::ModerationBlocked
        );
        assert_eq!(
            backend_error(OneShotError::Interrupted {
                detail: "child_eof".to_owned(),
            }),
            BackendError::LostOutput {
                detail: "child_eof".to_owned(),
            }
        );
    }
}
