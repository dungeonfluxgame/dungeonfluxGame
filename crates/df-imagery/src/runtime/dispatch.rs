//! Private provider selection and immutable supplier checkpoint recovery.

mod api;
mod codex;
mod prepare;

pub(super) use api::{execute_alpha, retain_api_failure};
pub(super) use prepare::{
    PinnedCredentials, ResolvedInputs, account, admit_image_quota, backend, extracts_alpha, model,
    moderation, pin_backend_credentials, pin_credentials, preflight, quality, references,
    resolve_inputs,
};

use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::ports::*;
use crate::execution::ImageExecutionJournal;
use crate::intent_codec::DecodedIntent;
use crate::{
    AlignAnchor, AssetDigest, BackendId, ImageConfig, ImageOperation, ImageTransform,
    Interpolation, ResizeMode, ResizeSpec, SourceRef, TransformSource, TransformSpec,
};

pub(super) struct ExecutedImage {
    pub bytes: Vec<u8>,
    pub units: Vec<crate::cost::CostUnits>,
    pub evidence: crate::cost::UsageEvidence,
}

pub(super) struct DispatchFailure {
    pub error: RuntimeError,
    pub usage: Option<ObservedDispatchUsage>,
    pub api: Option<Box<crate::backends::api::ApiCallError>>,
}

pub(super) struct ObservedDispatchUsage {
    pub units: Vec<crate::cost::CostUnits>,
    pub evidence: crate::cost::UsageEvidence,
    pub raw: Vec<u8>,
}

impl From<RuntimeError> for DispatchFailure {
    fn from(error: RuntimeError) -> Self {
        Self {
            error,
            usage: None,
            api: None,
        }
    }
}

pub(super) struct DispatchInput<'a> {
    pub context: &'a PublicationContext,
    pub intent: &'a DecodedIntent,
    pub config: &'a ImageConfig,
    /// The Codex home the host composed the runtime with (`RuntimeSettings::codex_home`).
    pub codex_home: Option<&'a std::path::Path>,
    pub timeout: Duration,
    pub resume: bool,
    pub telemetry: &'a dyn ImageRuntimeTelemetry,
    pub event_context: crate::telemetry::EventContext,
}

pub(super) async fn execute<E: ImageExecutionJournal, K: ImageCredentials>(
    input: DispatchInput<'_>,
    journal: &E,
    retained: ResolvedInputs,
    credentials: &K,
) -> Result<ExecutedImage, DispatchFailure> {
    if !matches!(input.intent.operation, ImageOperation::Transform(_))
        && backend(input.config, input.intent) == BackendId::CodexCli
    {
        if input.resume {
            return Err(RuntimeError::ProviderUnknown.into());
        }
        return codex::codex(input, retained.images).await;
    }
    api::execute_api(input, journal, retained, credentials).await
}

fn unit(category: &str, quantity: u64) -> crate::cost::CostUnits {
    crate::cost::CostUnits {
        category: category.to_owned(),
        quantity,
    }
}

fn prompt(intent: &DecodedIntent) -> Result<&crate::TextPrompt, RuntimeError> {
    match &intent.operation {
        ImageOperation::Generate(spec) => Ok(&spec.prompt),
        ImageOperation::Edit(spec) => Ok(&spec.prompt),
        _ => Err(RuntimeError::InvalidRecord),
    }
}

pub(super) async fn normalize_output(
    context: &PublicationContext,
    intent: &DecodedIntent,
    config: &ImageConfig,
    image: ExecutedImage,
    timeout: Duration,
) -> Result<ExecutedImage, RuntimeError> {
    let ExecutedImage {
        bytes,
        units,
        evidence,
    } = image;
    let pin = SourceRef {
        asset: crate::AssetId::from_bytes(&super::planned_publication(&context.stage)?.asset)
            .map_err(|_| RuntimeError::InvalidRecord)?,
        digest: AssetDigest::from_bytes(Sha256::digest(&bytes).into()),
        audience: intent.audience.clone(),
    };
    let dimensions = intent.output.delivered().dimensions();
    let resize = ResizeSpec::new(
        dimensions.width_px(),
        dimensions.height_px(),
        ResizeMode::Stretch,
        AlignAnchor::center(),
        Interpolation::Lanczos3,
        true,
        None,
    )
    .map_err(|_| RuntimeError::InvalidRecord)?;
    let spec = TransformSpec {
        source: TransformSource::Image(pin),
        steps: vec![ImageTransform::Resize(resize)],
    };
    let output = intent.output.delivered();
    let limits = config.request_limits;
    let transforms = config.transforms;
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or(RuntimeError::Expired)?;
    let output = tokio::task::spawn_blocking(move || {
        crate::raster::execute_transform(
            &spec,
            &output,
            &limits,
            &transforms,
            &|_| Ok(bytes.clone()),
            &|| {
                if Instant::now() < deadline {
                    Ok(())
                } else {
                    Err(crate::raster::RasterError::Cancelled)
                }
            },
        )
    })
    .await
    .map_err(|_| RuntimeError::WorkerFailed)?
    .map_err(|_| RuntimeError::UnsupportedCapability)?;
    Ok(ExecutedImage {
        bytes: output.bytes,
        units,
        evidence,
    })
}

#[cfg(test)]
mod tests {
    use df_assets::Audience;
    use df_types::{CampaignId, RunId};

    use super::*;
    use crate::backends::api::ImageModeration;
    use crate::{
        AlphaHandling, Dimensions, Encoding, ExecutionMode, Freshness, GenerateSpec,
        ImageContentRating, ImageOwner, ImagePipeline, OutputProfile, Purpose, PurposedUse,
        RasterOutputSpec, TextPrompt, VariantRole,
    };

    fn intent_with_rating(rating: ImageContentRating) -> DecodedIntent {
        let campaign = CampaignId::from_bytes(&[1; 16]).unwrap();
        let run = RunId::from_bytes(&[2; 16]).unwrap();
        let prompt = TextPrompt::new("a fantasy ranger at dusk", 1)
            .unwrap()
            .with_pipeline(ImagePipeline {
                revision: 1,
                moderation: None,
                rating,
                creator: None,
                inspection: None,
            })
            .unwrap();
        DecodedIntent {
            owner: ImageOwner::Run { campaign, run },
            purpose: PurposedUse {
                purpose: Purpose::CanonicalPerson,
                role: VariantRole::Primary,
            },
            operation: ImageOperation::Generate(GenerateSpec {
                prompt,
                references: Vec::new(),
            }),
            execution: ExecutionMode::Live,
            freshness: Freshness::ReuseCompatible,
            audience: Audience::CampaignShared(campaign),
            expected_source_revision: 1,
            output: OutputProfile::provider(
                Dimensions::new(1024, 1024).unwrap(),
                RasterOutputSpec::new(
                    Dimensions::new(512, 512).unwrap(),
                    AlphaHandling::Opaque,
                    Encoding::Png,
                )
                .unwrap(),
            ),
        }
    }

    #[test]
    fn mature_content_rating_maps_to_medium_moderation_instead_of_low() {
        let config = ImageConfig::defaults().unwrap();
        let mature = intent_with_rating(ImageContentRating::Mature);
        assert_eq!(moderation(&config, &mature), ImageModeration::Medium);

        let restrained = intent_with_rating(ImageContentRating::Restrained);
        assert_eq!(moderation(&config, &restrained), ImageModeration::Auto);
    }
}
