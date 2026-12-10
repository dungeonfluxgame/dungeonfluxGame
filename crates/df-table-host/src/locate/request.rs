//! The bodies, queries and replies of the locate routes, and why they refuse.
//!
//! Every route answers a `LocateReply<T>`: `{"outcome":"done","value":..}` or
//! `{"outcome":"rejected","error":{"error":"<key>",..},"message":".."}`, where the error is a
//! [`LocateError`] whose fields name the picture, region or value at fault.

use std::fmt;

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use df_imagery::identity_question::IdentifyError;
use df_imagery::oneshot_segment::{SegmentCause, SegmentationPrompt};
use df_providers::SendState;
use df_scene_layout::SceneLayout;

use super::limits::MAXIMUM_PICTURE_NAME_BYTES;
use crate::dev_http::{BodyError, DevReply, QueryError, RouteError};
use crate::forge::{ForgeSetupCause, ForgeSetupError};
use crate::io_cause::IoCause;
use crate::text::TextServiceCause;

/// The answer of a locate route: its value, or why it was refused.
pub type LocateReply<T> = DevReply<T, LocateError>;

/// What a scan looks for in a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanPrompt {
    /// Whole people (the default).
    #[default]
    Person,
    /// Heads only.
    Head,
}

impl ScanPrompt {
    pub const ALL: [Self; 2] = [Self::Person, Self::Head];

    pub fn key(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Head => "head",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|prompt| prompt.key() == key)
    }

    /// The prompt the imagery API asks with.
    pub fn segmentation(self) -> SegmentationPrompt {
        match self {
            Self::Person => SegmentationPrompt::Person,
            Self::Head => SegmentationPrompt::Head,
        }
    }
}

/// A scan request, as the dev CLI sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocateRequest {
    pub picture: String,
    #[serde(default)]
    pub prompt: Option<ScanPrompt>,
    #[serde(default)]
    pub masks: Option<u32>,
}

/// A search of a picture for one thing, by the words of what it is (`noun`, such as `hanging
/// signboard`): the regions the segmentation finds are answered, never stored as the picture's
/// layout (which stays the people's).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindRequest {
    pub picture: String,
    pub noun: String,
    #[serde(default)]
    pub masks: Option<u32>,
}

/// What a search found: each region of the thing, with the picture's size, and how long the
/// segmentation took. None found is an answer, not a refusal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundRegions {
    pub picture: String,
    pub duration_ms: u64,
    pub layout: SceneLayout,
}

/// A name for one region of a stored layout, or `None` to clear it, and the name a page shows for
/// that character (its persona's display name, such as `Lena`), which needs a label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelRequest {
    pub picture: String,
    /// The region: its number (from 0), its id or its current name.
    pub region: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
}

/// The query of `GET /dev/media/locate/show`: the picture to show the stored layout of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowQuery {
    pub picture: String,
}

/// One character to find, as the dev CLI sends it: its name, its look in words, and a library
/// picture of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterRequest {
    pub name: String,
    /// The name the story gives the character (`Lena`), shown on the page once a region is theirs.
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub portrait: Option<String>,
}

/// Names the regions of a picture's layout by asking which is which character.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentifyRequest {
    pub picture: String,
    pub characters: Vec<CharacterRequest>,
    #[serde(default)]
    pub min_confidence_permille: Option<u16>,
}

/// What a scan stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocatedLayout {
    pub picture: String,
    pub layout_file: String,
    pub duration_ms: u64,
    pub kept_labels: usize,
    pub layout: SceneLayout,
}

/// The stored layout of a picture, after a label change or for `show`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredLayout {
    pub picture: String,
    pub layout_file: String,
    pub layout: SceneLayout,
}

/// What a vision model said about the regions of a picture, and the layout after it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentifiedLayout {
    pub picture: String,
    /// The text profile (backend and model) the question went under.
    pub profile: String,
    pub duration_ms: u64,
    /// Whether the text service replayed an answer it had already qualified (no call).
    pub replayed: bool,
    pub rows: Vec<IdentityRow>,
    pub layout: SceneLayout,
}

/// What the model said about one character and what was done with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityRow {
    pub name: String,
    /// The region (numbered from 0, as `media locate show` numbers them) the model chose.
    pub region: Option<usize>,
    pub confidence_permille: u16,
    pub outcome: IdentityOutcome,
}

/// What was done with one character the model was asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentityOutcome {
    /// Its region now carries its name.
    Named,
    /// The model did not place it in the picture.
    NotFound,
    /// The model placed it below the confidence threshold; nothing changed.
    Unsure,
    /// The model gave its region to two characters; nothing changed.
    Conflict,
}

impl IdentityOutcome {
    pub const ALL: [Self; 4] = [Self::Named, Self::NotFound, Self::Unsure, Self::Conflict];

    /// The outcome as the audit line and the reply write it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Named => "named",
            Self::NotFound => "not_found",
            Self::Unsure => "unsure",
            Self::Conflict => "conflict",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|outcome| outcome.key() == key)
    }
}

/// Why the imagery API's segmentation gave no masks (`df_imagery::oneshot_segment::SegmentCause`
/// on the wire): the supplier's own cause, never one "supplier" bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanCause {
    Configuration,
    Picture,
    Refused,
    RateLimited,
    Quota,
    Unknown,
    Failure,
    Expired,
    Cancelled,
    Malformed,
}

impl ScanCause {
    pub const ALL: [Self; 10] = [
        Self::Configuration,
        Self::Picture,
        Self::Refused,
        Self::RateLimited,
        Self::Quota,
        Self::Unknown,
        Self::Failure,
        Self::Expired,
        Self::Cancelled,
        Self::Malformed,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Configuration => "configuration",
            Self::Picture => "picture",
            Self::Refused => "refused",
            Self::RateLimited => "rate_limited",
            Self::Quota => "quota",
            Self::Unknown => "unknown",
            Self::Failure => "failure",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
            Self::Malformed => "malformed",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|cause| cause.key() == key)
    }
}

impl From<SegmentCause> for ScanCause {
    fn from(cause: SegmentCause) -> Self {
        match cause {
            SegmentCause::Configuration => Self::Configuration,
            SegmentCause::Picture => Self::Picture,
            SegmentCause::Refused => Self::Refused,
            SegmentCause::RateLimited => Self::RateLimited,
            SegmentCause::Quota => Self::Quota,
            SegmentCause::Unknown => Self::Unknown,
            SegmentCause::Failure => Self::Failure,
            SegmentCause::Expired => Self::Expired,
            SegmentCause::Cancelled => Self::Cancelled,
            SegmentCause::Malformed => Self::Malformed,
        }
    }
}

/// How far a failed scan's request got toward the supplier (`df_providers::SendState` on the
/// wire): a request that may have been sent may have been paid for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanSendState {
    Unsent,
    PossiblySent,
    KnownSent,
}

impl ScanSendState {
    pub const ALL: [Self; 3] = [Self::Unsent, Self::PossiblySent, Self::KnownSent];

    pub fn key(self) -> &'static str {
        match self {
            Self::Unsent => "unsent",
            Self::PossiblySent => "possibly_sent",
            Self::KnownSent => "known_sent",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.key() == key)
    }
}

impl From<SendState> for ScanSendState {
    fn from(state: SendState) -> Self {
        match state {
            SendState::Unsent => Self::Unsent,
            SendState::PossiblySent => Self::PossiblySent,
            SendState::KnownSent => Self::KnownSent,
        }
    }
}

/// Why the imagery API could not prepare an identity question
/// (`df_imagery::identity_question::IdentifyError` on the wire).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionCause {
    Request,
    Picture,
    Malformed,
}

impl QuestionCause {
    pub const ALL: [Self; 3] = [Self::Request, Self::Picture, Self::Malformed];

    pub fn key(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Picture => "picture",
            Self::Malformed => "malformed",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|cause| cause.key() == key)
    }
}

impl From<IdentifyError> for QuestionCause {
    fn from(error: IdentifyError) -> Self {
        match error {
            IdentifyError::Request => Self::Request,
            IdentifyError::Picture => Self::Picture,
            IdentifyError::Malformed => Self::Malformed,
        }
    }
}

/// The stage of a scan or an identification at which work that had begun failed, as the
/// `LOCATE failed` and `LOCATE identify_stage` lines name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocateStage {
    /// Reading the picture and asking the imagery API for its masks.
    Scan,
    /// Writing the layout.
    Store,
    /// Reading the layout and pictures and preparing the identity question.
    Prepare,
    /// Asking the text service the identity question.
    Ask,
}

impl LocateStage {
    pub const ALL: [Self; 4] = [Self::Scan, Self::Store, Self::Prepare, Self::Ask];

    pub fn key(self) -> &'static str {
        match self {
            Self::Scan => "scan",
            Self::Store => "store",
            Self::Prepare => "prepare",
            Self::Ask => "ask",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|stage| stage.key() == key)
    }
}

/// A locate error at the stage of work where it happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocateStageError {
    pub stage: LocateStage,
    pub error: LocateError,
}

impl LocateStageError {
    /// `error` at `stage`, as a `map_err` closure takes it.
    pub fn at(stage: LocateStage) -> impl Fn(LocateError) -> Self {
        move |error| Self { stage, error }
    }
}

impl fmt::Display for LocateStageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the {} stage failed: {}",
            self.stage.key(),
            self.error
        )
    }
}

impl std::error::Error for LocateStageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// Why a locate request did not give a layout. Each variant names the value at fault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum LocateError {
    /// The request body is not the JSON the route reads.
    InvalidBody(BodyError),
    /// The query is not the one the route reads.
    InvalidQuery(QueryError),
    /// Not a picture of the media library: a plain file name with a picture extension.
    InvalidPictureName {
        name: String,
    },
    /// A mask count outside 1 to the supplier's bound.
    InvalidMaskCount {
        masks: u32,
    },
    /// A region label that is not a character name.
    InvalidLabel {
        label: String,
    },
    /// A confidence threshold above 1000 thousandths.
    InvalidMinimumConfidence {
        min_confidence_permille: u16,
    },
    /// An identification that names no character.
    NoCharacters,
    /// A search's words are blank, over 64 characters or hold a control character.
    InvalidNoun,
    /// `region` is not a region of the picture's layout, which has `region_count` regions named
    /// `names`.
    UnknownRegion {
        region: String,
        region_count: usize,
        names: Vec<String>,
    },
    PictureMissing {
        picture: String,
    },
    PictureUnreadable {
        picture: String,
        cause: IoCause,
    },
    /// The picture has no stored layout yet.
    NoLayout {
        picture: String,
    },
    LayoutUnreadable {
        picture: String,
        cause: IoCause,
    },
    /// The stored layout file does not read as a layout; `detail` is the reader's sentence.
    LayoutInvalid {
        picture: String,
        detail: String,
    },
    LayoutUnwritable {
        picture: String,
        cause: IoCause,
    },
    /// The stored layout was made from another version of the picture.
    StaleLayout {
        picture: String,
    },
    /// The layout changed while the identity question was asked.
    LayoutChanged {
        picture: String,
    },
    /// No fal key is in the host's environment.
    FalKeyMissing,
    /// The scan's supplier is Forge (`DF_SCAN_BACKEND=forge`) and the host has no client for it.
    ForgeNotConfigured {
        cause: ForgeSetupCause,
    },
    /// `DF_SCAN_BACKEND` names a supplier the host does not know.
    UnknownScanBackend,
    ScanFailed {
        cause: ScanCause,
        send_state: ScanSendState,
    },
    QuestionInvalid {
        cause: QuestionCause,
    },
    /// The text service is not configured; `missing` says what to set.
    TextServiceMissing {
        missing: String,
    },
    /// The text service gave no usable answer; `detail` is its own account, when it gave one.
    TextService {
        cause: TextServiceCause,
        detail: Option<String>,
    },
    /// The text-service operation key built from the question is not valid.
    InvalidOperationKey,
    /// The session spend pool does not have enough balance for a paid segmentation call.
    InsufficientPool {
        detail: String,
    },
    /// The blocking task stopped without an answer (it panicked or the runtime is stopping).
    Stopped,
}

impl LocateError {
    /// The error's serde tag, for the audit line.
    pub fn key(&self) -> &'static str {
        match self {
            Self::InvalidBody(_) => "invalid_body",
            Self::InvalidQuery(_) => "invalid_query",
            Self::InvalidPictureName { .. } => "invalid_picture_name",
            Self::InvalidMaskCount { .. } => "invalid_mask_count",
            Self::InvalidLabel { .. } => "invalid_label",
            Self::InvalidMinimumConfidence { .. } => "invalid_minimum_confidence",
            Self::NoCharacters => "no_characters",
            Self::InvalidNoun => "invalid_noun",
            Self::UnknownRegion { .. } => "unknown_region",
            Self::PictureMissing { .. } => "picture_missing",
            Self::PictureUnreadable { .. } => "picture_unreadable",
            Self::NoLayout { .. } => "no_layout",
            Self::LayoutUnreadable { .. } => "layout_unreadable",
            Self::LayoutInvalid { .. } => "layout_invalid",
            Self::LayoutUnwritable { .. } => "layout_unwritable",
            Self::StaleLayout { .. } => "stale_layout",
            Self::LayoutChanged { .. } => "layout_changed",
            Self::FalKeyMissing => "fal_key_missing",
            Self::ForgeNotConfigured { .. } => "forge_not_configured",
            Self::UnknownScanBackend => "unknown_scan_backend",
            Self::ScanFailed { .. } => "scan_failed",
            Self::QuestionInvalid { .. } => "question_invalid",
            Self::TextServiceMissing { .. } => "text_service_missing",
            Self::TextService { .. } => "text_service",
            Self::InvalidOperationKey => "invalid_operation_key",
            Self::InsufficientPool { .. } => "insufficient_pool",
            Self::Stopped => "stopped",
        }
    }

    /// The key of the error's typed cause, for the audit line, when it has one.
    pub fn cause_key(&self) -> Option<&'static str> {
        match self {
            Self::InvalidBody(error) => Some(error.cause.key()),
            Self::PictureUnreadable { cause, .. }
            | Self::LayoutUnreadable { cause, .. }
            | Self::LayoutUnwritable { cause, .. } => Some(cause.key()),
            Self::ScanFailed { cause, .. } => Some(cause.key()),
            Self::QuestionInvalid { cause } => Some(cause.key()),
            Self::TextService { cause, .. } => Some(cause.key()),
            _ => None,
        }
    }

    /// A file of `picture` that `error` kept from being read.
    pub(super) fn picture_unreadable(picture: &str, error: &std::io::Error) -> Self {
        Self::PictureUnreadable {
            picture: picture.to_owned(),
            cause: IoCause::from_kind(error.kind()),
        }
    }
}

impl fmt::Display for LocateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBody(error) => write!(formatter, "{error}"),
            Self::InvalidQuery(error) => write!(formatter, "{error}"),
            Self::InvalidPictureName { name } => write!(
                formatter,
                concat!(
                    "{:?} is not a picture of the media library (a file name of letters, digits, ",
                    "'_', '-' and '.' ending in .png, .webp, .jpg or .jpeg, at most {} bytes)"
                ),
                name, MAXIMUM_PICTURE_NAME_BYTES
            ),
            Self::InvalidMaskCount { masks } => write!(
                formatter,
                "masks={masks} is out of range: 1 to {}",
                df_imagery::oneshot_segment::MAXIMUM_MASKS
            ),
            Self::InvalidLabel { label } => write!(
                formatter,
                "label {label:?} is not a character name: 1 to {} letters, digits, '-' or '_'",
                df_scene_layout::MAXIMUM_NAME_CHARS
            ),
            Self::InvalidMinimumConfidence {
                min_confidence_permille,
            } => write!(
                formatter,
                "min={min_confidence_permille} is out of range: 0 to 1000 thousandths"
            ),
            Self::NoCharacters => formatter.write_str("name at least one character to look for"),
            Self::InvalidNoun => formatter.write_str(
                "say what to look for in a few words, at most 64 characters, on one line",
            ),
            Self::UnknownRegion {
                region,
                region_count,
                names,
            } => write!(
                formatter,
                concat!(
                    "{:?} is not a region of the layout, which has {} ",
                    "(a number from 0, an id such as r1a2b3c4d, or a name: {})"
                ),
                region,
                region_count,
                names.join(", ")
            ),
            Self::PictureMissing { picture } => {
                write!(formatter, "{picture} is not in the media library")
            }
            Self::PictureUnreadable { picture, cause } => {
                write!(formatter, "{picture} could not be read: {cause}")
            }
            Self::NoLayout { picture } => write!(
                formatter,
                "{picture} has no layout yet; scan it first with: media locate {picture}"
            ),
            Self::LayoutUnreadable { picture, cause } => write!(
                formatter,
                "{} could not be read: {cause}",
                super::layout_file_name(picture)
            ),
            Self::LayoutInvalid { picture, detail } => write!(
                formatter,
                "{} is not a layout: {detail}",
                super::layout_file_name(picture)
            ),
            Self::LayoutUnwritable { picture, cause } => write!(
                formatter,
                "{} could not be written: {cause}",
                super::layout_file_name(picture)
            ),
            Self::StaleLayout { picture } => write!(
                formatter,
                concat!(
                    "the layout of {0} was made from another version of the picture; ",
                    "scan it again with: media locate {0}"
                ),
                picture
            ),
            Self::LayoutChanged { picture } => write!(
                formatter,
                "the layout of {picture} changed while the question was asked; ask again"
            ),
            Self::FalKeyMissing => formatter.write_str(concat!(
                "no fal key in the host's environment: ",
                "set DF_FAL_KEY (or FAL_KEY) before `df-table serve`"
            )),
            Self::ForgeNotConfigured { cause } => {
                write!(formatter, "{}", ForgeSetupError { cause: *cause })
            }
            Self::UnknownScanBackend => write!(
                formatter,
                "{} names no scan supplier: set it to fal or forge, or unset it",
                super::scan::SCAN_BACKEND_VARIABLE
            ),
            Self::ScanFailed { cause, send_state } => write!(
                formatter,
                "the imagery API's segmentation did not give masks ({}; the request was {})",
                cause.key(),
                send_state.key()
            ),
            Self::QuestionInvalid { cause } => write!(
                formatter,
                "the identity question could not be prepared ({})",
                cause.key()
            ),
            Self::TextServiceMissing { missing } => formatter.write_str(missing),
            Self::TextService {
                cause,
                detail: None,
            } => write!(formatter, "the text service {cause}"),
            Self::TextService {
                cause,
                detail: Some(detail),
            } => write!(formatter, "the text service {cause} ({detail})"),
            Self::InvalidOperationKey => formatter.write_str("the operation key is not valid"),
            Self::InsufficientPool { detail } => {
                write!(formatter, "session pool cannot cover scan: {detail}")
            }
            Self::Stopped => formatter.write_str("the locate task stopped without an answer"),
        }
    }
}

impl std::error::Error for LocateError {}

impl From<BodyError> for LocateError {
    fn from(error: BodyError) -> Self {
        Self::InvalidBody(error)
    }
}

impl RouteError for LocateError {
    fn status(&self) -> StatusCode {
        match self {
            Self::InvalidBody(_)
            | Self::InvalidQuery(_)
            | Self::InvalidPictureName { .. }
            | Self::InvalidMaskCount { .. }
            | Self::InvalidLabel { .. }
            | Self::InvalidMinimumConfidence { .. }
            | Self::NoCharacters
            | Self::InvalidNoun
            | Self::UnknownRegion { .. }
            | Self::QuestionInvalid { .. } => StatusCode::BAD_REQUEST,
            Self::PictureMissing { .. } | Self::NoLayout { .. } => StatusCode::NOT_FOUND,
            Self::StaleLayout { .. } | Self::LayoutChanged { .. } => StatusCode::CONFLICT,
            Self::FalKeyMissing
            | Self::ForgeNotConfigured { .. }
            | Self::UnknownScanBackend
            | Self::TextServiceMissing { .. } => StatusCode::SERVICE_UNAVAILABLE,
            Self::InsufficientPool { .. } => StatusCode::PAYMENT_REQUIRED,
            Self::ScanFailed { .. } | Self::TextService { .. } => StatusCode::BAD_GATEWAY,
            Self::PictureUnreadable { .. }
            | Self::LayoutUnreadable { .. }
            | Self::LayoutInvalid { .. }
            | Self::LayoutUnwritable { .. }
            | Self::InvalidOperationKey
            | Self::Stopped => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}
