//! What crosses `/dev/media/generate`: the body of a request, the jobs it answers with and the
//! typed reasons it refuses.
//!
//! Every answer is the shared `DevReply` envelope: a POST answers `GenerateReply<JobView>` (the
//! job running on, or its stored picture when the caller waited) and a GET
//! `GenerateReply<Vec<JobView>>`. A refusal is `Rejected` with a `GenerateError`, also for a job
//! the caller waited for that ended without a picture. The route and the command line read and
//! write these types, so a rename breaks the build instead of a running command.

use std::fmt;
use std::path::PathBuf;

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use super::backend::{BackendError, BackendLimits};
use super::model::{
    Aspect, GenerateRequestError, ImageRequest, InferenceSteps, PictureSize, Priority, Purpose,
    SheetPick, ThingReference,
};
use crate::dev_http::{BodyError, DevReply, RouteError};
use crate::io_cause::IoCause;

/// The answer of a picture generator route.
pub type GenerateReply<T> = DevReply<T, GenerateError>;

/// The body of `POST /dev/media/generate`. Without a purpose the picture is a background; without
/// a shape it has its purpose's default shape. With `wait` the answer comes when the job ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerateRequest {
    pub prompt: String,
    pub name: String,
    #[serde(default)]
    pub purpose: Option<Purpose>,
    #[serde(default)]
    pub aspect: Option<Aspect>,
    #[serde(default)]
    pub wait: bool,
    /// A picture of the media library to edit instead of making a new one (`bar.png`).
    #[serde(default)]
    pub base: Option<String>,
    /// Pictures of the media library the new picture follows for the people's looks, in order
    /// (character reference sheets such as `ref-warrior.png`). Every backend of the host attaches
    /// them; a host without this field refuses a body that has it, so none is dropped silently.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<String>,
    /// Pictures of the media library that show how things in the new picture look (an item's
    /// close-up), each with what it shows, attached after `references`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub things: Vec<ThingReference>,
    /// What the picture must not show, a few plain words each: the backend's negative prompt when
    /// it takes one, otherwise a line of the text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub avoid: Vec<String>,
    /// Pictures of the media library the caller would have attached but left out for want of
    /// room (the backend takes only so many): never sent, only written to the job's audit line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
    /// How urgent the picture is: an emergency one (an action a character declares they are doing
    /// right now) is put first by a backend that has a queue of its own, as Forge does.
    #[serde(default, skip_serializing_if = "Priority::is_normal")]
    pub priority: Priority,
    /// Which view of the people's reference sheets the picture is shown; none: the front view for
    /// an edit, the whole sheet for a picture painted anew.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<SheetPick>,
}

/// The body of `POST /dev/media/backend`: the image backend new jobs start on. Codex runs with the
/// settings the host was started with; Forge with the studio's address and project the host was
/// started with (`DF_FORGE_URL`, `DF_FORGE_PROJECT`), or `url` and `project` when given. Forge also
/// takes a `size` (`WxH`) that replaces every picture's own size and `steps` that replace the
/// studio's default; both stay until the next switch. Every variant is a struct, so a field
/// another backend takes is refused, not ignored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "backend", deny_unknown_fields)]
pub enum BackendSwitch {
    #[serde(rename = "codex-cli")]
    CodexCli {},
    #[serde(rename = "forge")]
    Forge {
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        project: Option<String>,
        #[serde(default)]
        size: Option<PictureSize>,
        #[serde(default)]
        steps: Option<InferenceSteps>,
    },
    #[serde(rename = "openai")]
    OpenAi {
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        base_url: Option<String>,
        #[serde(default)]
        size: Option<PictureSize>,
    },
}

impl BackendSwitch {
    /// The serde name of the backend asked for.
    pub fn key(&self) -> &'static str {
        match self {
            Self::CodexCli {} => "codex-cli",
            Self::Forge { .. } => "forge",
            Self::OpenAi { .. } => df_providers::OPENAI_IMAGE_BACKEND,
        }
    }
}

/// What `/dev/media/backend` answers: the backend new jobs start on, what it takes, and how many
/// jobs are running (each on the backend it started on).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendView {
    pub backend: String,
    pub limits: BackendLimits,
    pub running: u64,
    /// The size every picture is made at, when a switch set one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<PictureSize>,
    /// The steps every picture is made with, when a switch set them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<InferenceSteps>,
    /// The soft cap on the pictures a plate request the host builds itself carries (the limits
    /// above already show the lower of it and the backend's maximum).
    #[serde(default = "default_reference_cap")]
    pub reference_cap: usize,
}

fn default_reference_cap() -> usize {
    super::limits::DEFAULT_REFERENCE_CAP
}

/// The body of `POST /dev/media/references`: the soft cap on the pictures a plate request the host
/// builds itself carries, from one. It never lifts a request above the backend's own maximum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceCap {
    pub maximum: std::num::NonZeroUsize,
}

impl GenerateRequest {
    /// The checked request this body asks for: its prompt, name, purpose and shape, the picture it
    /// edits, the pictures it follows and what it must not show.
    pub fn checked(&self) -> Result<ImageRequest, GenerateRequestError> {
        let request = ImageRequest::new(&self.prompt, &self.name, self.purpose, self.aspect)?;
        let request = match &self.base {
            Some(base) => request.editing(base)?,
            None => request,
        };
        Ok(request
            .following(&self.references)?
            .showing(&self.things)?
            .avoiding(&self.avoid)
            .leaving_out(&self.left_out)
            .prioritised(self.priority)
            .showing_sheets(self.sheet))
    }
}

/// One job as the routes show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobView {
    pub job: u64,
    pub name: String,
    pub deadline_ms: u64,
    pub elapsed_ms: u64,
    #[serde(flatten)]
    pub state: JobState,
}

/// How a job stands, tagged `"state"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum JobState {
    Running,
    /// The picture is in the media library. `sidecar` is the provenance file, when the host was
    /// told where to write one.
    Stored {
        provenance: Box<Provenance>,
        sidecar: Option<Sidecar>,
    },
    /// The job ended without a stored picture.
    Failed {
        error: GenerateError,
        message: String,
    },
}

/// What happened to the provenance sidecar of a stored picture. A sidecar that could not be
/// written never fails the job: the picture is already stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sidecar {
    Written { path: PathBuf },
    NotWritten { path: PathBuf, cause: IoCause },
}

/// What is known about how a stored picture was made. The prompt is here, in full, because this is
/// the record that goes next to the picture; it is never in an audit line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Provenance {
    pub backend: String,
    pub purpose: Purpose,
    pub aspect: Aspect,
    pub requested_width_px: u32,
    pub requested_height_px: u32,
    pub prompt: String,
    pub sent_text: String,
    /// The negative prompt sent beside the text, when the backend takes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub negative: Option<String>,
    pub duration_ms: u64,
    pub deadline_ms: u64,
    pub width_px: u32,
    pub height_px: u32,
    pub mime: String,
    pub bytes: u64,
    pub sha256: String,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    /// The file in the media library.
    pub media_file: String,
    /// What the file is, when the host stored it as it came.
    pub note: String,
}

/// Why delivered bytes are not the picture the backend says they are. On the wire it is tagged
/// `"cause"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cause", rename_all = "snake_case")]
pub enum PictureCause {
    /// The file is empty.
    Empty,
    /// The bytes do not start like a picture of the type the backend named.
    NotOfType { mime: String },
    /// The backend reported no size.
    NoSize,
}

impl PictureCause {
    /// The serde name of the variant.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::NotOfType { .. } => "not_of_type",
            Self::NoSize => "no_size",
        }
    }
}

impl fmt::Display for PictureCause {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("the backend delivered an empty file"),
            Self::NotOfType { mime } => {
                write!(formatter, "the delivered bytes are not a {mime} picture")
            }
            Self::NoSize => formatter.write_str("the delivered picture has no size"),
        }
    }
}

/// Why a picture generator call was refused, or a job ended without a picture. `job` is the job's
/// number once one was started. The typed error or cause inside is flattened into the variant, so
/// its key is always the `"cause"` field: `{"error":"backend","job":3,"cause":"no_login",..}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum GenerateError {
    /// The body is not the JSON the route reads.
    InvalidBody(BodyError),
    /// The request is not one a generation can start from.
    InvalidRequest(GenerateRequestError),
    /// A picture of this name is being generated.
    NameBusy { name: String },
    /// The backend is not ready, or it gave no picture.
    Backend {
        job: Option<u64>,
        #[serde(flatten)]
        backend: BackendError,
    },
    /// The backend delivered bytes that are not a picture; nothing was stored.
    InvalidPicture {
        job: u64,
        #[serde(flatten)]
        cause: PictureCause,
    },
    /// The media library did not take the picture. `detail` is the library's sentence: its
    /// `media_store::AddError` is not a wire type yet.
    StoreFailed { job: u64, detail: String },
    /// The picture to edit could not be read from the media library.
    BaseUnreadable {
        job: u64,
        base: String,
        cause: IoCause,
    },
    /// A reference could not be read from the media library.
    ReferenceUnreadable {
        job: u64,
        reference: String,
        cause: IoCause,
    },
    /// A blocking task of the job stopped without an answer (it panicked or the runtime is
    /// stopping).
    Stopped { job: Option<u64> },
}

impl GenerateError {
    /// The serde name of the variant.
    pub fn key(&self) -> &'static str {
        match self {
            Self::InvalidBody(_) => "invalid_body",
            Self::InvalidRequest(_) => "invalid_request",
            Self::NameBusy { .. } => "name_busy",
            Self::Backend { .. } => "backend",
            Self::InvalidPicture { .. } => "invalid_picture",
            Self::StoreFailed { .. } => "store_failed",
            Self::BaseUnreadable { .. } => "base_unreadable",
            Self::ReferenceUnreadable { .. } => "reference_unreadable",
            Self::Stopped { .. } => "stopped",
        }
    }

    /// The key of the typed cause inside, for an audit line.
    pub fn cause_key(&self) -> Option<&'static str> {
        match self {
            Self::InvalidBody(error) => Some(error.cause.key()),
            Self::InvalidRequest(error) => Some(error.key()),
            Self::Backend { backend, .. } => Some(backend.key()),
            Self::InvalidPicture { cause, .. } => Some(cause.key()),
            Self::BaseUnreadable { cause, .. } | Self::ReferenceUnreadable { cause, .. } => {
                Some(cause.key())
            }
            Self::NameBusy { .. } | Self::StoreFailed { .. } | Self::Stopped { .. } => None,
        }
    }

    /// The job this ended, when one was started.
    pub fn job(&self) -> Option<u64> {
        match self {
            Self::Backend { job, .. } | Self::Stopped { job } => *job,
            Self::InvalidPicture { job, .. }
            | Self::StoreFailed { job, .. }
            | Self::BaseUnreadable { job, .. }
            | Self::ReferenceUnreadable { job, .. } => Some(*job),
            Self::InvalidBody(_) | Self::InvalidRequest(_) | Self::NameBusy { .. } => None,
        }
    }
}

impl fmt::Display for GenerateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBody(error) => write!(formatter, "{error}"),
            Self::InvalidRequest(error) => write!(formatter, "{error}"),
            Self::NameBusy { name } => write!(
                formatter,
                concat!(
                    "a picture named '{}' is already being generated; wait for it or use ",
                    "another name"
                ),
                name
            ),
            Self::Backend { backend, .. } => write!(formatter, "{backend}"),
            Self::InvalidPicture { cause, .. } => {
                write!(formatter, "{cause}; nothing was stored")
            }
            Self::StoreFailed { detail, .. } => {
                write!(
                    formatter,
                    "the media library did not take the picture: {detail}"
                )
            }
            Self::BaseUnreadable { base, cause, .. } => write!(
                formatter,
                "the picture to edit, {base}, could not be read from the media library: {cause}"
            ),
            Self::ReferenceUnreadable {
                reference, cause, ..
            } => write!(
                formatter,
                "the reference {reference} could not be read from the media library: {cause}"
            ),
            Self::Stopped { .. } => {
                formatter.write_str("a task of the generation stopped without an answer")
            }
        }
    }
}

impl std::error::Error for GenerateError {}

impl RouteError for GenerateError {
    fn status(&self) -> StatusCode {
        match self {
            Self::InvalidBody(_) | Self::InvalidRequest(_) => StatusCode::BAD_REQUEST,
            Self::NameBusy { .. } => StatusCode::CONFLICT,
            Self::Backend { backend, .. } => backend.status(),
            Self::InvalidPicture { .. } => StatusCode::BAD_GATEWAY,
            Self::BaseUnreadable { .. } | Self::ReferenceUnreadable { .. } => {
                StatusCode::BAD_REQUEST
            }
            Self::StoreFailed { .. } | Self::Stopped { .. } => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl From<BodyError> for GenerateError {
    fn from(error: BodyError) -> Self {
        Self::InvalidBody(error)
    }
}

impl From<GenerateRequestError> for GenerateError {
    fn from(error: GenerateRequestError) -> Self {
        Self::InvalidRequest(error)
    }
}
