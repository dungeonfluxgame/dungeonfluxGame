//! The live finisher video: HappyWan, Wan 3.0, Wan 2.7, or ByteDance Seedance 2 on fal, through
//! `df_providers`' fal media adapter (submit, status until done, result and the clip's fetch;
//! never a retry). It is built only when the settings name `fal` with a spend cap and a key
//! (planning/battle-finisher.md), and no default test runs it against fal. The provider's types
//! stay in this module, and so does the clip check the fake's clips pass too ([`clip_audio`]).
use std::fmt;
use std::future;
use std::net::IpAddr;
use std::time::Duration;

use base64::Engine;
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use df_model::checkpoint::{AssetKind, AssetReference, Basis, ContentDigest, ExecutionMode, JobId};
use df_provider_api::{
    RequestBasis, RequestBinding, RequestIdentity, RequestLimits, RequestModality,
    RequestOwnerState, RequestUsage, VideoSemantics,
};
use df_providers::{
    FalCdnPin, FalMediaConfig, FalMediaError, FalMediaFamily, FalQueueObservation,
    FalReferenceFrame, FalVideoBasis, FalVideoProfile, FalVideoRequest, FalVideoSemantics,
    NativeFalMediaProvider, ProviderFailureClass, ProviderLimits, is_valid_credential,
    registered_fal_media_provider,
};
use df_types::{
    OperationId, RecoveryEpoch, RevisionLabel, RunId, SessionId, SessionRevision, Usage, UsageUnit,
};

use super::settings::FinisherProvider;
use super::video::{
    FinisherPicture, FinisherRequest, FinisherVideo, FinisherVideoError, ProviderCause, VideoFuture,
};

/// fal's hosts a clip is fetched from, pinned to the addresses they resolve to when a call
/// starts: its media hosts and the output bucket's host Seedance stores results on (the fetcher
/// refuses any other host, and on the bucket host any other bucket).
const FAL_MEDIA_HOSTS: [&str; 4] = [
    "fal.media",
    "v3.fal.media",
    "v3b.fal.media",
    "storage.googleapis.com",
];
/// The most addresses pinned for one host: the fetcher pins at most 16 in all.
const ADDRESSES_PER_HOST: usize = 4;
/// How often the queue is asked whether the clip is done.
const STATUS_EVERY: Duration = Duration::from_secs(4);
/// One queue call's own bound, inside the whole call's deadline.
const QUEUE_CALL_TIMEOUT: Duration = Duration::from_secs(60);
/// The largest request body: the prompt and inline multi-panel reference sheets.
const MAXIMUM_REQUEST_BYTES: usize = 16 * 1024 * 1024;
/// The largest answer kept: the queue's replies and the clip.
const MAXIMUM_RESPONSE_BYTES: usize = 128 * 1024 * 1024;
/// A clip may be this much shorter than asked, or a second longer.
const SHORTER_SLACK: Duration = Duration::from_millis(500);
const LONGER_SLACK: Duration = Duration::from_secs(1);

/// Maps a frame's short side to the fal resolution tier string (`480p`, `720p`, or `1080p`).
fn resolution_label(width_px: u32, height_px: u32) -> Result<&'static str, FinisherVideoError> {
    match width_px.min(height_px) {
        480 => Ok("480p"),
        720 => Ok("720p"),
        1080 => Ok("1080p"),
        _ => Err(contract()),
    }
}

/// Whether a clip carries a sound track: `Some` when `bytes` are an MP4 the page can play (one
/// H.264 video track and at most one AAC track, checked the same way the adapter checks a
/// Seedance or Wan R2V clip it fetched), `None` otherwise.
pub fn clip_audio(bytes: &[u8]) -> Option<bool> {
    NativeFalMediaProvider::inspect_seedance_video(bytes)
        .ok()
        .map(|(_, audio)| audio)
}

/// Live finisher video on fal (HappyWan, Wan 3.0, Wan 2.7, or Seedance 2), for one endpoint, with
/// the fal key. The key is never printed.
pub struct FalSeedanceVideo {
    model: String,
    credential: String,
}

/// Alias naming the multi-model fal finisher adapter (HappyWan, Wan 3.0, Wan 2.7, Seedance 2).
pub type FalFinisherVideo = FalSeedanceVideo;

impl fmt::Debug for FalSeedanceVideo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FalSeedanceVideo")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

/// Why the live video could not be set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FalSetupError {
    /// The endpoint is not one the adapter can request and check.
    InvalidModel,
    /// The key is not a usable credential.
    InvalidKey,
}

impl fmt::Display for FalSetupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidModel => formatter.write_str("the fal endpoint is not a known video one"),
            Self::InvalidKey => formatter.write_str("the fal key is not usable"),
        }
    }
}

impl std::error::Error for FalSetupError {}

impl FalSeedanceVideo {
    /// Checks the endpoint and the key; nothing is sent.
    pub fn new(model: &str, credential: &str) -> Result<Self, FalSetupError> {
        FalMediaConfig::live(FalMediaFamily::Video, Vec::new())
            .with_video_model(model)
            .map_err(|_| FalSetupError::InvalidModel)?;
        if !is_valid_credential(credential) {
            return Err(FalSetupError::InvalidKey);
        }
        Ok(Self {
            model: model.to_owned(),
            credential: credential.to_owned(),
        })
    }

    async fn run(
        &self,
        request: &FinisherRequest,
        deadline: Duration,
    ) -> Result<Vec<u8>, FinisherVideoError> {
        let started = Instant::now();
        let config = FalMediaConfig::live(FalMediaFamily::Video, pinned_hosts().await?)
            .with_video_model(&self.model)
            .map_err(provider_error)?;
        let limits = ProviderLimits::new(
            QUEUE_CALL_TIMEOUT.min(deadline),
            MAXIMUM_REQUEST_BYTES,
            MAXIMUM_RESPONSE_BYTES,
        )
        .build();
        let provider = registered_fal_media_provider(config, &self.credential, limits)
            .map_err(provider_error)?;
        let semantic = semantics(&self.model, request)?;
        let digest = request_digest(&self.model, request);
        let current = binding(&digest, semantic.clone(), deadline)?;
        let seconds = u64::from(request.seconds);
        let video_request = FalVideoRequest::new(
            binding(&digest, semantic, deadline)?,
            b"",
            RequestUsage::new(
                0,
                Duration::from_secs(seconds),
                Usage::new(u128::from(seconds) * 1000, UsageUnit::VideoMillisecond),
            ),
            RequestLimits::new(
                MAXIMUM_REQUEST_BYTES,
                0,
                deadline,
                Usage::new(
                    u128::from(seconds) * 1000 + LONGER_SLACK.as_millis(),
                    UsageUnit::VideoMillisecond,
                ),
            )
            .map_err(|_| contract())?,
            owner(&current, started),
        )
        .map_err(|_| contract())?;
        let mut job = provider
            .submit_video(&video_request, owner(&current, started), future::pending())
            .await
            .map_err(provider_error)?;
        loop {
            tokio::time::sleep(STATUS_EVERY).await;
            let observed = job
                .status(owner(&current, started), future::pending())
                .await
                .map_err(provider_error)?;
            match observed {
                FalQueueObservation::Completed { .. } => break,
                FalQueueObservation::Pending(_) | FalQueueObservation::Unknown(_) => continue,
                FalQueueObservation::Failed { request_id, .. } => {
                    return Err(FinisherVideoError::Provider {
                        cause: ProviderCause::Failed,
                        request_id: Some(request_id.as_str().to_owned()),
                        http_status: None,
                    });
                }
            }
        }
        let completion = job
            .result(owner(&current, started), future::pending())
            .await
            .map_err(provider_error)?
            .complete(owner(&current, started))
            .map_err(provider_error)?;
        completion
            .outputs
            .into_iter()
            .next()
            .map(|output| output.bytes().to_vec())
            .ok_or_else(contract)
    }
}

impl FinisherVideo for FalSeedanceVideo {
    fn provider(&self) -> FinisherProvider {
        FinisherProvider::Fal
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn generate<'a>(&'a self, request: &'a FinisherRequest, deadline: Duration) -> VideoFuture<'a> {
        Box::pin(self.run(request, deadline))
    }
}

fn contract() -> FinisherVideoError {
    FinisherVideoError::Provider {
        cause: ProviderCause::Contract,
        request_id: None,
        http_status: None,
    }
}

fn provider_error(error: FalMediaError) -> FinisherVideoError {
    let cause = match error.failure_class() {
        ProviderFailureClass::InvalidRequest | ProviderFailureClass::Denied => {
            ProviderCause::Refused
        }
        ProviderFailureClass::Deadline => ProviderCause::Deadline,
        ProviderFailureClass::Contract => ProviderCause::Contract,
        ProviderFailureClass::Capacity
        | ProviderFailureClass::Unavailable
        | ProviderFailureClass::Cancelled
        | ProviderFailureClass::Unknown => ProviderCause::Failed,
    };
    df_observe::record_audit_line(
        "BATTLE",
        format!(
            "BATTLE finisher fal_error cause={:?} class={} request={} status={} detail={:?}",
            error.cause,
            cause.key(),
            error.request_id.as_ref().map_or("none", |id| id.as_str()),
            error
                .http
                .as_ref()
                .map_or_else(|| "none".to_owned(), |facts| facts.status.to_string()),
            error.http.as_ref().map_or("", |facts| facts.body.as_str()),
        ),
    );
    FinisherVideoError::Provider {
        cause,
        request_id: error.request_id.map(|id| id.as_str().to_owned()),
        http_status: error.http.map(|facts| facts.status),
    }
}

/// Pins each resolvable fal media host to the public addresses it resolves to now.
/// Hosts with no DNS record (e.g. apex `fal.media`) are skipped; if no host resolves at all,
/// the call fails before submitting anything.
async fn pinned_hosts() -> Result<Vec<FalCdnPin>, FinisherVideoError> {
    let mut pins = Vec::new();
    for host in FAL_MEDIA_HOSTS {
        let Ok(resolved) = tokio::net::lookup_host((host, 443)).await else {
            continue;
        };
        let addresses: Vec<IpAddr> = resolved
            .map(|address| address.ip())
            .take(ADDRESSES_PER_HOST)
            .collect();
        // A host that resolves to nothing usable is left out; the fetch then refuses its clips.
        if let Ok(pin) = FalCdnPin::new(host, &addresses) {
            pins.push(pin);
        }
    }
    if pins.is_empty() {
        return Err(FinisherVideoError::Provider {
            cause: ProviderCause::Failed,
            request_id: None,
            http_status: None,
        });
    }
    Ok(pins)
}

/// What the endpoint is asked: the prompt, each picture inline, and a clip of the request's
/// shape (`480p`, `720p`, or `1080p`) and length.
pub(crate) fn semantics(
    model: &str,
    request: &FinisherRequest,
) -> Result<FalVideoSemantics, FinisherVideoError> {
    let seconds = Duration::from_secs(u64::from(request.seconds));
    let resolution = resolution_label(request.width_px, request.height_px)?;
    let reference_frames = request
        .references
        .iter()
        .map(reference_frame)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(VideoSemantics {
        locale: None,
        prompt: request.prompt.clone(),
        reference_frames,
        output_profile: FalVideoProfile {
            model: model.to_owned(),
            duration_seconds: request.seconds,
            resolution: resolution.to_owned(),
            width: request.width_px,
            height: request.height_px,
            accepted_duration_min: seconds.saturating_sub(SHORTER_SLACK),
            accepted_duration_max: seconds + LONGER_SLACK,
            seed: 0,
            safety: true,
            prompt_expansion: false,
        },
    })
}

fn reference_frame(picture: &FinisherPicture) -> Result<FalReferenceFrame, FinisherVideoError> {
    let encoded = base64::engine::general_purpose::STANDARD.encode(&picture.bytes);
    Ok(FalReferenceFrame {
        asset: AssetReference {
            key: RevisionLabel::new(Some(&picture.art)).map_err(|_| contract())?,
            digest: ContentDigest(Sha256::digest(&picture.bytes).into()),
            byte_length: u64::try_from(picture.bytes.len()).map_err(|_| contract())?,
            kind: AssetKind::Image,
        },
        locator: format!("data:{};base64,{encoded}", picture.format.mime()),
    })
}

/// The request's own digest, which names its job and operation.
fn request_digest(model: &str, request: &FinisherRequest) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(model.as_bytes());
    hasher.update(request.prompt.as_bytes());
    for picture in &request.references {
        hasher.update(Sha256::digest(&picture.bytes));
    }
    hasher.finalize().into()
}

/// The job binding the adapter checks every call against.
fn binding(
    digest: &[u8; 32],
    semantic: FalVideoSemantics,
    deadline: Duration,
) -> Result<RequestBinding<FalVideoBasis>, FinisherVideoError> {
    let half = |range: std::ops::Range<usize>| digest.get(range).ok_or_else(contract);
    let identity = |bytes: &[u8]| -> Result<[u8; 16], FinisherVideoError> {
        let mut id: [u8; 16] = bytes.try_into().map_err(|_| contract())?;
        // An all-zero id is refused; the last byte keeps it nonzero.
        id[15] |= 1;
        Ok(id)
    };
    let (first, second) = (identity(half(0..16)?)?, identity(half(16..32)?)?);
    Ok(RequestBinding {
        identity: RequestIdentity {
            basis: Basis {
                session: SessionId::from_bytes(&first).map_err(|_| contract())?,
                run: RunId::from_bytes(&second).map_err(|_| contract())?,
                revision: SessionRevision::new(RecoveryEpoch::new(1).map_err(|_| contract())?, 1),
            },
            job: JobId::from_bytes(&first).map_err(|_| contract())?,
            operation: OperationId::from_bytes(&second).map_err(|_| contract())?,
            generation: 1,
        },
        semantic_basis: RequestBasis {
            modality: RequestModality::Video,
            source: ContentDigest(*digest),
            rights_revision: RevisionLabel::new(Some("battle-finisher")).map_err(|_| contract())?,
            output_format_revision: RevisionLabel::new(Some("mp4-h264-silent"))
                .map_err(|_| contract())?,
            semantic,
        },
        mode: ExecutionMode::Live,
        deadline,
    })
}

fn owner(
    current: &RequestBinding<FalVideoBasis>,
    started: Instant,
) -> RequestOwnerState<'_, FalVideoBasis> {
    RequestOwnerState {
        current: Some(current),
        elapsed: started.elapsed(),
        cancelled: false,
    }
}
