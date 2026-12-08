//! The finisher's video port, [`FinisherVideo`], and its fake, [`FakeFinisherVideo`]: a fixture
//! clip read from the battle assets after a pretend delay, so the whole finisher runs without a
//! provider. The live adapter is [`super::fal::FalSeedanceVideo`]. Which one runs is the
//! settings' choice ([`super::settings::FinisherProvider`]).
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use serde::Deserialize;

use super::settings::FinisherProvider;

/// A clip on its way: the MP4's bytes, or why there is none.
pub type VideoFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<u8>, FinisherVideoError>> + Send + 'a>>;

/// What makes finishing-move clips. One call is one paid attempt at most: an adapter never retries.
pub trait FinisherVideo: Send + Sync {
    fn provider(&self) -> FinisherProvider;
    /// The endpoint or fixture the clips come from; part of a clip's cache key.
    fn model(&self) -> &str;
    /// The clip `request` describes, within `deadline`.
    fn generate<'a>(&'a self, request: &'a FinisherRequest, deadline: Duration) -> VideoFuture<'a>;
}

/// What a clip is asked for with: the prompt, the pictures it names as `@Image1`.. in order,
/// and the clip's length and frame.
#[derive(Clone, PartialEq, Eq)]
pub struct FinisherRequest {
    pub prompt: String,
    pub references: Vec<FinisherPicture>,
    pub seconds: u32,
    pub width_px: u32,
    pub height_px: u32,
}

impl fmt::Debug for FinisherRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FinisherRequest")
            .field("references", &self.references.len())
            .field("seconds", &self.seconds)
            .finish_non_exhaustive()
    }
}

/// One reference picture: its art id in the sprite manifest and its encoded bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct FinisherPicture {
    pub art: String,
    pub format: PictureFormat,
    pub bytes: Vec<u8>,
}

/// A reference picture's encoding, read from its first bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PictureFormat {
    Webp,
    Png,
    Jpeg,
}

impl PictureFormat {
    /// The format `bytes` are in, when it is one a provider takes.
    pub fn of(bytes: &[u8]) -> Option<Self> {
        match bytes {
            [
                b'R',
                b'I',
                b'F',
                b'F',
                _,
                _,
                _,
                _,
                b'W',
                b'E',
                b'B',
                b'P',
                ..,
            ] => Some(Self::Webp),
            [0x89, b'P', b'N', b'G', ..] => Some(Self::Png),
            [0xff, 0xd8, 0xff, ..] => Some(Self::Jpeg),
            _ => None,
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::Webp => "image/webp",
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }
}

/// Why a provider call failed, as its adapter classed it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderCause {
    /// The provider refused the request (a field, the key, the content).
    Refused,
    /// The provider or the network failed; whether it was billed is unknown.
    Failed,
    /// The answer broke the provider's contract (an unexpected shape or clip).
    Contract,
    Deadline,
}

impl ProviderCause {
    pub fn key(self) -> &'static str {
        match self {
            Self::Refused => "refused",
            Self::Failed => "failed",
            Self::Contract => "contract",
            Self::Deadline => "deadline",
        }
    }
}

/// Why no clip came back.
#[derive(Debug)]
pub enum FinisherVideoError {
    /// The fake's fixture clip could not be read.
    Fixture(std::io::Error),
    /// The provider call failed; the supplier's request id and HTTP status when it named them.
    Provider {
        cause: ProviderCause,
        request_id: Option<String>,
        http_status: Option<u16>,
    },
}

impl fmt::Display for FinisherVideoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fixture(error) => write!(formatter, "the fixture clip cannot be read: {error}"),
            Self::Provider { cause, .. } => {
                write!(formatter, "the video call failed: {}", cause.key())
            }
        }
    }
}

impl std::error::Error for FinisherVideoError {}

/// The finisher's folder in the battle assets, and its manifest there.
pub const FINISHER_DIRECTORY: &str = "finisher";
pub const FINISHER_MANIFEST_FILE: &str = "manifest.json";

/// `assets/battle/finisher/manifest.json`: the fake's fixture clip, by its path in that folder.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FinisherManifest {
    pub version: u32,
    pub fake_clip: String,
    /// How the fixture was made.
    pub fake_clip_source: String,
}

/// The fixture clip `manifest.json` in `assets_directory`'s finisher folder names, or why it
/// cannot be read.
pub fn fixture_clip(assets_directory: &Path) -> Result<PathBuf, String> {
    let folder = assets_directory.join(FINISHER_DIRECTORY);
    let path = folder.join(FINISHER_MANIFEST_FILE);
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let manifest: FinisherManifest =
        serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    let relative = Path::new(&manifest.fake_clip);
    if relative.is_absolute()
        || relative
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return Err(format!("{}: fake_clip leaves the folder", path.display()));
    }
    Ok(folder.join(relative))
}

/// The fake: it waits `delay` (a provider's time to answer), then answers the fixture clip.
#[derive(Clone, Debug)]
pub struct FakeFinisherVideo {
    clip: PathBuf,
    delay: Duration,
}

impl FakeFinisherVideo {
    pub fn new(clip: PathBuf, delay: Duration) -> Self {
        Self { clip, delay }
    }
}

impl FinisherVideo for FakeFinisherVideo {
    fn provider(&self) -> FinisherProvider {
        FinisherProvider::Fake
    }

    fn model(&self) -> &str {
        "fixture"
    }

    fn generate<'a>(
        &'a self,
        _request: &'a FinisherRequest,
        _deadline: Duration,
    ) -> VideoFuture<'a> {
        Box::pin(async move {
            tokio::time::sleep(self.delay).await;
            let clip = self.clip.clone();
            tokio::task::spawn_blocking(move || std::fs::read(clip))
                .await
                .map_err(|_| {
                    FinisherVideoError::Fixture(std::io::Error::other("the read was interrupted"))
                })?
                .map_err(FinisherVideoError::Fixture)
        })
    }
}
