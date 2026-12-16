//! Profiles, configuration, error contracts, and completion types for FAL media jobs.

use std::{fmt, net::SocketAddr, time::Duration};

use df_model::checkpoint::AssetReference;
use df_provider_api::{
    CheckedModalityRequest, RequestBasis, RequestError, RequestOwnerState, SoundRequest,
    SoundSemantics, VideoRequest, VideoSemantics,
};
use df_types::{Usage, UsageUnit};

use crate::media_container::{EncodedMediaFacts, MediaContainerCause};
use crate::native_http::{NativeHttpResponse, is_loopback_socket};
use crate::native_media_fetch::FalCdnPin;
use crate::{FalQueueObservation, NativeHttpCause, ProviderFailureClass, ProviderRequestId};

use super::job::FalMediaJob;
use super::models::{
    FalMediaFamily, KLING_O1_IMAGE_TO_VIDEO, WanReferenceFamily, allows_audio_track, seedance,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FalVideoProfile {
    pub model: String,
    pub duration_seconds: u32,
    pub resolution: String,
    pub width: u32,
    pub height: u32,
    pub accepted_duration_min: Duration,
    pub accepted_duration_max: Duration,
    pub seed: u32,
    pub safety: bool,
    pub prompt_expansion: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FalSoundProfile {
    pub model: String,
    pub duration_seconds: u32,
    pub steps: u32,
    pub seed: u32,
    pub safety: bool,
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub accepted_duration_min: Duration,
    pub accepted_duration_max: Duration,
}

#[derive(Clone, PartialEq, Eq)]
pub struct FalReferenceFrame {
    pub asset: AssetReference,
    pub locator: String,
}

impl fmt::Debug for FalReferenceFrame {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FalReferenceFrame")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FalLoopFrames {
    pub first: u64,
    pub end_exclusive: u64,
}

pub type FalVideoSemantics = VideoSemantics<String, FalVideoProfile, FalReferenceFrame>;
pub type FalSoundSemantics = SoundSemantics<String, FalSoundProfile, Option<FalLoopFrames>>;
pub type FalVideoBasis = RequestBasis<FalVideoSemantics>;
pub type FalSoundBasis = RequestBasis<FalSoundSemantics>;
pub type FalVideoJob<'a> = FalMediaJob<'a, FalVideoSemantics>;
pub type FalSoundJob<'a> = FalMediaJob<'a, FalSoundSemantics>;
pub type FalVideoCompletionEvent =
    df_provider_api::VideoEvent<ProviderRequestId, (), FalQueueObservation, Vec<EncodedFalMedia>>;

pub type FalVideoRequest = VideoRequest<String, FalVideoProfile, FalReferenceFrame>;
pub type FalSoundRequest = SoundRequest<String, FalSoundProfile, Option<FalLoopFrames>>;

/// Native factory configuration. Fixture sockets are literal loopback and explicit.
pub struct FalMediaConfig {
    pub(super) family: FalMediaFamily,
    pub(super) fixture_api: Option<SocketAddr>,
    pub(super) fixture_media: Option<SocketAddr>,
    pub(super) pins: Vec<FalCdnPin>,
    /// A video endpoint other than the family's default, chosen by a validated setting.
    pub(super) video_model: Option<String>,
}

impl FalMediaConfig {
    pub fn live(family: FalMediaFamily, pins: Vec<FalCdnPin>) -> Self {
        Self {
            family,
            fixture_api: None,
            fixture_media: None,
            pins,
            video_model: None,
        }
    }

    /// Selects the video endpoint. Only the endpoints this adapter has a body and checks for are
    /// accepted; anything else refuses before a request is built.
    pub fn with_video_model(mut self, model: &str) -> Result<Self, FalMediaError> {
        if self.family != FalMediaFamily::Video
            || (model != FalMediaFamily::Video.model()
                && model != KLING_O1_IMAGE_TO_VIDEO
                && seedance(model).is_none()
                && WanReferenceFamily::from_model(model).is_none())
        {
            return Err(error(FalMediaCause::Profile, None));
        }
        self.video_model = Some(model.to_owned());
        Ok(self)
    }

    /// The endpoint id requests for this configuration are sent to.
    pub fn model(&self) -> &str {
        self.video_model
            .as_deref()
            .unwrap_or_else(|| self.family.model())
    }

    pub fn loopback_fixture(
        family: FalMediaFamily,
        api: SocketAddr,
        media: SocketAddr,
    ) -> Result<Self, FalMediaError> {
        if !is_loopback_socket(api) || !is_loopback_socket(media) {
            return Err(error(FalMediaCause::Profile, None));
        }
        Ok(Self {
            family,
            fixture_api: Some(api),
            fixture_media: Some(media),
            pins: Vec::new(),
            video_model: None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FalMediaCause {
    Profile,
    Payload,
    Reference,
    QueueIdentity,
    QueueUrls,
    Json,
    Status,
    NotCompleted,
    Owner(RequestError),
    Transport(NativeHttpCause),
    Container(MediaContainerCause),
    Metadata,
    UsageOverrun,
    /// The live price lookup failed or answered something unusable; nothing was submitted.
    Pricing,
}

impl fmt::Display for FalMediaCause {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Profile => formatter.write_str("the media profile is invalid"),
            Self::Payload => formatter.write_str("the media request payload is invalid"),
            Self::Reference => formatter.write_str("a reference frame is invalid"),
            Self::QueueIdentity => formatter.write_str("the queue answer named no request id"),
            Self::QueueUrls => formatter.write_str("the queue answer named no usable URLs"),
            Self::Json => formatter.write_str("the answer is not valid JSON"),
            Self::Status => formatter.write_str("the supplier answered a failure status"),
            Self::NotCompleted => formatter.write_str("the media request has not completed"),
            Self::Owner(cause) => write!(formatter, "the request owner refused it ({cause:?})"),
            Self::Transport(cause) => write!(formatter, "the media call failed: {cause}"),
            Self::Container(cause) => write!(formatter, "the media output is unusable: {cause}"),
            Self::Metadata => formatter.write_str("the media output metadata is unusable"),
            Self::UsageOverrun => formatter.write_str("the media usage exceeded its bound"),
            Self::Pricing => formatter.write_str("the media price lookup failed"),
        }
    }
}

impl std::error::Error for FalMediaCause {}

/// Safe retained facts on rejection. Supplier identity and observed usage survive failure.
#[derive(Debug)]
pub struct FalMediaError {
    pub cause: FalMediaCause,
    pub request_id: Option<ProviderRequestId>,
    pub observed_usage: Option<Usage>,
    /// What the supplier answered, when the failure came with an HTTP response.
    pub http: Option<FalHttpFacts>,
}

impl fmt::Display for FalMediaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.cause.fmt(formatter)
    }
}

/// The message is the cause's own, so the cause is not repeated as a source.
impl std::error::Error for FalMediaError {}

/// The supplier's HTTP answer to a failed call: the status and a bounded excerpt of the body with
/// the credential, long opaque tokens (an echoed image) and control characters removed. It is safe
/// to log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FalHttpFacts {
    pub status: u16,
    pub body: String,
}

/// The longest body excerpt kept, in characters.
const MAXIMUM_FAILURE_BODY_CHARACTERS: usize = 400;
/// A run of this many token characters is opaque data (a key, a data URI) and is not kept.
const OPAQUE_RUN_CHARACTERS: usize = 32;

pub(super) fn http_facts(response: &NativeHttpResponse, credential: &str) -> FalHttpFacts {
    let mut text = String::from_utf8_lossy(&response.body).into_owned();
    if !credential.is_empty() {
        text = text.replace(credential, "[credential]");
    }
    let mut kept = String::new();
    let mut run = String::new();
    fn flush(run: &mut String, kept: &mut String) {
        if run.chars().count() >= OPAQUE_RUN_CHARACTERS {
            kept.push_str("[opaque]");
        } else {
            kept.push_str(run);
        }
        run.clear();
    }
    for character in text.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '+' | '/' | '=' | '_' | '-') {
            run.push(character);
        } else {
            flush(&mut run, &mut kept);
            kept.push(if character.is_control() {
                ' '
            } else {
                character
            });
        }
    }
    flush(&mut run, &mut kept);
    FalHttpFacts {
        status: response.status,
        body: kept.chars().take(MAXIMUM_FAILURE_BODY_CHARACTERS).collect(),
    }
}

pub(super) fn error(cause: FalMediaCause, id: Option<&ProviderRequestId>) -> FalMediaError {
    FalMediaError {
        cause,
        request_id: id.cloned(),
        observed_usage: None,
        http: None,
    }
}

impl FalMediaError {
    pub(super) fn with_http(mut self, facts: &FalHttpFacts) -> Self {
        self.http = Some(facts.clone());
        self
    }

    pub fn failure_class(&self) -> ProviderFailureClass {
        match self.cause {
            FalMediaCause::Owner(RequestError::Cancelled) => ProviderFailureClass::Cancelled,
            FalMediaCause::Owner(RequestError::DeadlineExceeded) => ProviderFailureClass::Deadline,
            FalMediaCause::Transport(cause) => cause.failure_class(),
            FalMediaCause::Profile
            | FalMediaCause::Payload
            | FalMediaCause::Reference
            | FalMediaCause::Owner(_) => ProviderFailureClass::InvalidRequest,
            FalMediaCause::Status | FalMediaCause::QueueIdentity | FalMediaCause::QueueUrls => {
                ProviderFailureClass::Unknown
            }
            _ => ProviderFailureClass::Contract,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FalCancellationObservation {
    Requested,
    AlreadyCompleted,
    NotFound,
    Unknown,
}

/// Complete encoded bytes and structural facts. No durable AssetReference is minted.
pub struct EncodedFalMedia {
    pub(super) bytes: Vec<u8>,
    pub(super) facts: EncodedMediaFacts,
}

impl EncodedFalMedia {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn facts(&self) -> EncodedMediaFacts {
        self.facts
    }
}

impl fmt::Debug for EncodedFalMedia {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EncodedFalMedia")
            .field("byte_length", &self.bytes.len())
            .field("facts", &self.facts)
            .finish()
    }
}

pub struct PreparedFalMediaResponse<'a, Semantic> {
    pub(super) request: &'a CheckedModalityRequest<Semantic>,
    pub(super) id: ProviderRequestId,
    pub(super) usage: Usage,
    pub(super) outputs: Vec<EncodedFalMedia>,
}

impl<Semantic> fmt::Debug for PreparedFalMediaResponse<'_, Semantic> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PreparedFalMediaResponse")
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct FalMediaCompletion {
    pub identity: df_provider_api::RequestIdentity,
    pub request_id: ProviderRequestId,
    pub usage: Usage,
    pub outputs: Vec<EncodedFalMedia>,
}

impl<Semantic: Eq> PreparedFalMediaResponse<'_, Semantic> {
    /// Fresh current-owner validation is required after all network work and before output
    /// consumption.
    pub fn complete(
        self,
        owner: RequestOwnerState<'_, RequestBasis<Semantic>>,
    ) -> Result<FalMediaCompletion, FalMediaError> {
        self.request
            .validate_current(owner)
            .map_err(|cause| FalMediaError {
                cause: FalMediaCause::Owner(cause),
                request_id: Some(self.id.clone()),
                observed_usage: Some(self.usage),
                http: None,
            })?;
        Ok(FalMediaCompletion {
            identity: self.request.binding().identity,
            request_id: self.id,
            usage: self.usage,
            outputs: self.outputs,
        })
    }
}

impl FalMediaCompletion {
    pub fn into_video_event(self) -> Result<FalVideoCompletionEvent, FalMediaError> {
        if self.usage.unit() != UsageUnit::VideoMillisecond {
            return Err(error(FalMediaCause::Profile, Some(&self.request_id)));
        }
        Ok(df_provider_api::ProviderEvent {
            provider_request_id: df_provider_api::ProviderRequestId(self.request_id),
            usage: self.usage,
            kind: df_provider_api::VideoEventKind::Completed {
                identity: self.identity,
                output: self.outputs,
            },
        })
    }

    pub fn into_sound_event(
        self,
    ) -> Result<df_provider_api::SoundEvent<ProviderRequestId, Vec<EncodedFalMedia>>, FalMediaError>
    {
        if self.usage.unit() != UsageUnit::AudioMillisecond {
            return Err(error(FalMediaCause::Profile, Some(&self.request_id)));
        }
        Ok(df_provider_api::ProviderEvent {
            provider_request_id: df_provider_api::ProviderRequestId(self.request_id),
            usage: self.usage,
            kind: df_provider_api::SoundEventKind::Completed {
                identity: self.identity,
                output: self.outputs,
            },
        })
    }
}

pub(super) enum ExpectedMedia {
    Video(FalVideoProfile),
    Sound(FalSoundProfile, Option<FalLoopFrames>),
}

impl ExpectedMedia {
    pub(super) fn mime(&self) -> &'static str {
        match self {
            Self::Video(_) => "video/mp4",
            Self::Sound(_, _) => "audio/wav",
        }
    }

    /// Whether the output file may leave out its `content_type`: Seedance and Wan R2V output
    /// objects make only `url` required. The fetched bytes are still asked for as, and checked as,
    /// MP4.
    pub(super) fn content_type_optional(&self) -> bool {
        matches!(self, Self::Video(profile) if allows_audio_track(&profile.model))
    }
}
