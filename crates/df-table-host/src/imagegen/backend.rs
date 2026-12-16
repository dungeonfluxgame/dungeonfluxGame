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

mod codex;
mod forge;
mod openai;

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};

use df_imagery::oneshot;
use df_providers::OPENAI_IMAGE_BACKEND;

pub use self::codex::{CodexBackend, CodexSettings, default_work_root, extra_arguments};
#[cfg(test)]
pub(super) use self::codex::{codex_prompt, codex_prompt_within};
pub use self::forge::ForgeImageBackend;
#[cfg(test)]
pub(super) use self::forge::forge_image_job;
pub use self::openai::OpenAiImageBackend;
#[cfg(test)]
pub(super) use self::openai::openai_error;

use super::limits::MAXIMUM_PICTURES;
use super::model::{BackendRequest, GeneratedImage, InferenceSteps, PictureSize};
use super::request::BackendSwitch;
use crate::forge::{FORGE_BACKEND, client_from_environment, client_with};
use crate::io_cause::IoCause;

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

        use super::codex::backend_error;
        use super::{BackendError, CodexBackend, extra_arguments};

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
