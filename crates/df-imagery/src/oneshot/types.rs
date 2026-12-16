//! Public configuration, request, image, and error contracts for one-shot Codex CLI generation.

use std::path::PathBuf;
use std::time::Duration;

use crate::backends::codex_cli::protocol::is_moderation_policy_code;
use crate::backends::codex_cli::{CodexError, GenerationFailureKind, UnknownReason};
use crate::listed::listed_enum;
use crate::output::Dimensions;

/// The backend's name in provenance.
pub const BACKEND_NAME: &str = "codex-cli";

/// Longest request text this entry point accepts, in characters.
pub const MAXIMUM_PROMPT_CHARS: usize = 16_000;

/// The most pictures one request attaches: the base, when there is one, and the references.
pub const MAXIMUM_PICTURES: usize = crate::request::DEFAULT_MAX_REFERENCES;

/// The largest single protocol line, in bytes. A finished picture arrives as one base64 line, so
/// the backend's own small default (1 MiB) loses every real picture as lost output; the durable
/// service allows 24 MiB, and the owner wants large limits.
pub const MAXIMUM_MESSAGE_BYTES: u64 = 64 * 1024 * 1024;

/// The most the child may write to standard output over one attempt, in bytes.
pub const MAXIMUM_STDOUT_BYTES: u64 = 256 * 1024 * 1024;

/// What to run and where.
#[derive(Debug, Clone)]
pub struct OneShotConfig {
    /// Absolute path of the Codex executable.
    pub executable: PathBuf,
    /// An absolute folder that exists, outside any git repository and any folder holding an
    /// `AGENTS.md`; each attempt gets its own subfolder here and removes it afterwards.
    pub work_root: PathBuf,
    /// An explicit agent model, when the owner wants one.
    pub agent_model: Option<String>,
    /// The signed-in Codex home the child runs with (its `CODEX_HOME`), whose
    /// `generated_images` folder may hold the picture. `None` looks only in the attempt folder.
    pub codex_home: Option<PathBuf>,
    /// Extra CLI arguments inserted after built-in `-c` overrides and before `app-server`
    /// (e.g. from `DF_IMAGERY_CODEX_ARGS`).
    pub extra_args: Vec<String>,
    /// Reasoning effort override (`"low"` by default, e.g. from `DF_IMAGERY_CODEX_EFFORT`).
    pub reasoning_effort: Option<String>,
    /// The absolute limit for the whole attempt.
    pub deadline: Duration,
}

/// One picture to make.
#[derive(Debug, Clone)]
pub struct OneShotRequest {
    /// The request text, at most `MAXIMUM_PROMPT_CHARS` characters.
    pub prompt: String,
    /// The size asked for. The Codex image tool decides the real size.
    pub width_px: u32,
    pub height_px: u32,
    /// A picture to edit instead of making a new one: the result keeps it and changes what the
    /// prompt says. PNG, JPEG or WebP bytes.
    pub base: Option<Vec<u8>>,
    /// Pictures the result follows (a person's look, say), attached in order after the base.
    /// PNG, JPEG or WebP bytes; with the base, at most `MAXIMUM_PICTURES`.
    pub references: Vec<Vec<u8>>,
}

/// A verified picture and what is known about how it was made.
#[derive(Debug, Clone, PartialEq)]
pub struct OneShotImage {
    pub bytes: Vec<u8>,
    /// The type read from the delivered bytes: `image/png`, `image/jpeg` or `image/webp`.
    pub mime: &'static str,
    /// The real size read from the delivered bytes, not the size asked for.
    pub width_px: u32,
    pub height_px: u32,
    pub sha256_hex: String,
    pub elapsed: Duration,
    /// Token counts when the CLI reported them.
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    /// Whether the attempt's folder was removed. A leftover costs only disk space, never the
    /// picture, so the caller records it.
    pub cleanup: Result<(), CleanupError>,
}

listed_enum! {
    keyed
    /// Why an attempt's folder was not removed: the operating system's error kind, or the
    /// blocking task that removes it stopped.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum CleanupCause {
        NotFound,
        PermissionDenied,
        ResourceBusy,
        DirectoryNotEmpty,
        ReadOnlyFilesystem,
        Other,
        /// The blocking task that removes the folder stopped before it reported.
        Stopped,
    }
}

impl CleanupCause {
    /// A closed lowercase key for logs.
    pub fn key(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::PermissionDenied => "permission_denied",
            Self::ResourceBusy => "resource_busy",
            Self::DirectoryNotEmpty => "directory_not_empty",
            Self::ReadOnlyFilesystem => "read_only_filesystem",
            Self::Other => "other",
            Self::Stopped => "stopped",
        }
    }

    pub(super) fn from_io(kind: std::io::ErrorKind) -> Self {
        use std::io::ErrorKind;
        match kind {
            ErrorKind::NotFound => Self::NotFound,
            ErrorKind::PermissionDenied => Self::PermissionDenied,
            ErrorKind::ResourceBusy => Self::ResourceBusy,
            ErrorKind::DirectoryNotEmpty => Self::DirectoryNotEmpty,
            ErrorKind::ReadOnlyFilesystem => Self::ReadOnlyFilesystem,
            _ => Self::Other,
        }
    }
}

/// An attempt's folder that was not removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanupError {
    pub cause: CleanupCause,
}

impl std::fmt::Display for CleanupError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "the attempt folder was not removed: {}",
            self.cause.key()
        )
    }
}

impl std::error::Error for CleanupError {}

/// Why no picture came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OneShotError {
    /// The configuration cannot run an attempt at all.
    InvalidConfig(&'static str),
    /// The request was refused before any work.
    InvalidRequest(&'static str),
    /// The deadline ended the attempt. The provider may still have done the work.
    Timeout,
    /// The attempt was interrupted or its output was lost after work may have started.
    Interrupted { detail: String },
    /// The account's usage limit stopped the attempt.
    UsageLimited,
    /// The provider declined the prompt under its content/safety moderation policy.
    ModerationBlocked,
    /// The CLI could not be started: `kind` is the operating system's error kind.
    Transport { kind: String },
    /// The service refused or failed the turn, or its output could not be verified.
    Refused { detail: String },
    /// The picture was made but its file could not be read back.
    Unreadable { kind: String },
    /// A blocking task, the private runtime or local disk work failed inside this process.
    Internal,
}

impl OneShotError {
    /// A closed lowercase key for logs and typed answers.
    pub fn key(&self) -> &'static str {
        match self {
            Self::InvalidConfig(_) => "invalid_config",
            Self::InvalidRequest(_) => "invalid_request",
            Self::Timeout => "timeout",
            Self::Interrupted { .. } => "interrupted",
            Self::UsageLimited => "usage_limited",
            Self::ModerationBlocked => "moderation_blocked",
            Self::Transport { .. } => "transport",
            Self::Refused { .. } => "refused",
            Self::Unreadable { .. } => "unreadable",
            Self::Internal => "internal",
        }
    }
}

impl std::fmt::Display for OneShotError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidConfig(reason) => write!(formatter, "invalid config: {reason}"),
            Self::InvalidRequest(reason) => write!(formatter, "invalid request: {reason}"),
            Self::Timeout => formatter.write_str("the attempt timed out"),
            Self::Interrupted { detail } => {
                write!(formatter, "the attempt was interrupted ({detail})")
            }
            Self::UsageLimited => formatter.write_str("the account usage limit was reached"),
            Self::ModerationBlocked => {
                formatter.write_str("the prompt was declined by content moderation")
            }
            Self::Transport { kind } => write!(formatter, "the cli could not start: {kind}"),
            Self::Refused { detail } => write!(formatter, "the turn was refused: {detail}"),
            Self::Unreadable { kind } => write!(formatter, "the picture was unreadable: {kind}"),
            Self::Internal => formatter.write_str("the attempt failed inside this process"),
        }
    }
}

impl std::error::Error for OneShotError {}

pub(super) fn map_failure(error: CodexError) -> OneShotError {
    match error {
        CodexError::Configuration(_) => {
            OneShotError::InvalidConfig("the backend refused its setup")
        }
        CodexError::Request(_) => OneShotError::InvalidRequest("the backend refused the request"),
        CodexError::Transport { kind } => OneShotError::Transport {
            kind: format!("{kind:?}"),
        },
        CodexError::GenerationFailed {
            kind: GenerationFailureKind::UsageLimited { .. },
        } => OneShotError::UsageLimited,
        CodexError::GenerationFailed {
            kind: GenerationFailureKind::Reported { kind },
        } if is_moderation_policy_code(&kind) => OneShotError::ModerationBlocked,
        CodexError::GenerationFailed {
            kind: GenerationFailureKind::Reported { kind },
        } => OneShotError::Refused {
            detail: format!("generation_failed:{kind}"),
        },
        CodexError::Refused { code } if is_moderation_policy_code(&code) => {
            OneShotError::ModerationBlocked
        }
        CodexError::Refused { code } => OneShotError::Refused {
            detail: format!("rpc_refused:{code}"),
        },
        CodexError::TurnFailed { status } if is_moderation_policy_code(&status) => {
            OneShotError::ModerationBlocked
        }
        CodexError::TurnFailed { status } => OneShotError::Refused {
            detail: format!("turn_failed:{status}"),
        },
        CodexError::NoArtifact => OneShotError::Refused {
            detail: "no_artifact".to_owned(),
        },
        CodexError::LostOutput => OneShotError::Interrupted {
            detail: "handshake_lost_output".to_owned(),
        },
        CodexError::Internal => OneShotError::Internal,
        other => OneShotError::Refused {
            detail: format!("{other:?}"),
        },
    }
}

pub(super) fn map_unknown(reason: UnknownReason) -> OneShotError {
    match reason {
        UnknownReason::Deadline => OneShotError::Timeout,
        other => OneShotError::Interrupted {
            detail: other.detail().to_owned(),
        },
    }
}

/// Names a work root that cannot hold an attempt as a configuration failure, with its cause in the
/// reason. Any other local failure (a full disk, a quota, a locked file) happens on a well
/// configured host, so it is a failure inside this process, never "not configured".
pub(super) fn map_work_folder_failure(kind: std::io::ErrorKind) -> OneShotError {
    use std::io::ErrorKind;
    match kind {
        ErrorKind::NotADirectory | ErrorKind::AlreadyExists => {
            OneShotError::InvalidConfig("the work folder path runs through a file, not a folder")
        }
        ErrorKind::NotFound | ErrorKind::InvalidInput | ErrorKind::InvalidFilename => {
            OneShotError::InvalidConfig("the work folder path is not a usable folder path")
        }
        ErrorKind::PermissionDenied => {
            OneShotError::InvalidConfig("the work folder does not let this process create folders")
        }
        ErrorKind::ReadOnlyFilesystem => {
            OneShotError::InvalidConfig("the work folder is on a read-only file system")
        }
        _ => OneShotError::Internal,
    }
}

pub(super) fn dimensions(request: &OneShotRequest) -> Result<Dimensions, OneShotError> {
    Dimensions::new(request.width_px, request.height_px)
        .map_err(|_| OneShotError::InvalidRequest("the size asked for is not a valid size"))
}
