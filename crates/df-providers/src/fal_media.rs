//! Caller-driven FAL media queue and complete encoded candidate acquisition.
//! No paid retry, asset publication, codec decoding, rights or billing authority.

mod job;
mod models;
mod payload;
mod provider;
mod types;

#[cfg(test)]
mod tests;

pub use job::FalMediaJob;
pub use models::{
    FalMediaFamily, HAPPY_WAN_PRIME_REFERENCE_TO_VIDEO, HAPPY_WAN_REFERENCE_TO_VIDEO,
    HAPPY_WAN_US_PRIME_REFERENCE_TO_VIDEO, KLING_O1_IMAGE_TO_VIDEO, SEEDANCE_2_FAST_IMAGE_TO_VIDEO,
    SEEDANCE_2_FAST_REFERENCE_TO_VIDEO, SEEDANCE_2_IMAGE_TO_VIDEO, SEEDANCE_2_REFERENCE_TO_VIDEO,
    SEEDANCE_25_FLASH_REFERENCE_TO_VIDEO, SEEDANCE_25_IMAGE_TO_VIDEO,
    SEEDANCE_25_REFERENCE_TO_VIDEO, SEEDANCE_25_US_REFERENCE_TO_VIDEO,
    WAN_3_PRIME_REFERENCE_TO_VIDEO, WAN_3_REFERENCE_TO_VIDEO, WAN_27_REFERENCE_TO_VIDEO,
};
pub use provider::NativeFalMediaProvider;
pub use types::{
    EncodedFalMedia, FalCancellationObservation, FalHttpFacts, FalLoopFrames, FalMediaCause,
    FalMediaCompletion, FalMediaConfig, FalMediaError, FalReferenceFrame, FalSoundBasis,
    FalSoundJob, FalSoundProfile, FalSoundRequest, FalSoundSemantics, FalVideoBasis,
    FalVideoCompletionEvent, FalVideoJob, FalVideoProfile, FalVideoRequest, FalVideoSemantics,
    PreparedFalMediaResponse,
};
