//! Provider routing, preflight validation, credential pinning, quota admission, and source resolution.

use sha2::{Digest, Sha256};

use super::super::ports::*;
use super::api::api_error;
use crate::backends::api::{self, ImageModeration};
use crate::intent_codec::DecodedIntent;
use crate::{
    AlphaHandling, BackendId, GenerationQuality, ImageConfig, ImageOperation, ImageTransform,
    SourceRef, TransformSource,
};

pub(in crate::runtime) fn backend(config: &ImageConfig, intent: &DecodedIntent) -> BackendId {
    config
        .purpose(intent.purpose.purpose)
        .backend_override
        .unwrap_or(config.default_backend)
}

/// Whether the delivered image needs its transparency extracted by a separate stage. Fal and
/// Codex generate an opaque picture; only the OpenAI and BFL paths ask the generator for alpha.
pub(in crate::runtime) fn extracts_alpha(config: &ImageConfig, intent: &DecodedIntent) -> bool {
    matches!(
        backend(config, intent),
        BackendId::Fal | BackendId::CodexCli
    ) && matches!(
        intent.output.delivered().alpha(),
        AlphaHandling::PreserveAlpha
    )
}

pub(in crate::runtime) fn model(
    config: &ImageConfig,
    intent: &DecodedIntent,
) -> Result<String, RuntimeError> {
    let selected = backend(config, intent);
    let gate = config.backend(selected);
    let configured = config
        .purpose(intent.purpose.purpose)
        .model_override
        .as_ref()
        .or(match &intent.operation {
            ImageOperation::Generate(spec) if spec.references.is_empty() => {
                gate.generation_model.as_ref()
            }
            _ => gate.edit_model.as_ref(),
        })
        .or(gate.model.as_ref());
    if selected == BackendId::CodexCli {
        if config
            .purpose(intent.purpose.purpose)
            .model_override
            .is_some()
            || [
                &gate.model,
                &gate.generation_model,
                &gate.edit_model,
                &gate.alpha_model,
            ]
            .iter()
            .any(|model| model.is_some())
        {
            return Err(RuntimeError::UnsupportedCapability);
        }
        return Ok("codex-image-profile".to_owned());
    }
    Ok(configured
        .map(|value| value.as_str().to_owned())
        .unwrap_or_else(|| match selected {
            BackendId::OpenAi => api::GPT_25_FLARE_MODEL_ID.to_owned(),
            BackendId::Fal => match &intent.operation {
                ImageOperation::Generate(spec) if spec.references.is_empty() => {
                    api::fal::FLUX_ULTRA.to_owned()
                }
                _ => api::fal::FLUX_KONTEXT_MULTI.to_owned(),
            },
            BackendId::Bfl => api::bfl::BFL_FLUX3_IMAGE.to_owned(),
            BackendId::CodexCli => "codex-image-profile".to_owned(),
        }))
}

pub(in crate::runtime) fn account(
    config: &ImageConfig,
    intent: &DecodedIntent,
) -> crate::AccountHandle {
    config
        .purpose(intent.purpose.purpose)
        .account_override
        .as_ref()
        .unwrap_or(&config.backend(backend(config, intent)).account)
        .clone()
}
pub(in crate::runtime) fn moderation(
    config: &ImageConfig,
    intent: &DecodedIntent,
) -> ImageModeration {
    match config.purpose(intent.purpose.purpose).moderation_override {
        Some(crate::ProviderModeration::Low) => ImageModeration::Low,
        Some(crate::ProviderModeration::Auto) => ImageModeration::Auto,
        None if intent
            .operation
            .pipeline()
            .is_some_and(|pipeline| pipeline.rating == crate::ImageContentRating::Mature) =>
        {
            ImageModeration::Medium
        }
        None => ImageModeration::Auto,
    }
}

pub(in crate::runtime) fn quality(
    config: &ImageConfig,
    intent: &DecodedIntent,
) -> Option<GenerationQuality> {
    config
        .purpose(intent.purpose.purpose)
        .quality_override
        .or(config.quality.provider_quality)
}

pub(in crate::runtime) fn preflight(
    config: &ImageConfig,
    intent: &DecodedIntent,
) -> Result<(), RuntimeError> {
    if !config.purpose(intent.purpose.purpose).enabled {
        return Err(RuntimeError::Disabled);
    }
    if matches!(intent.operation, ImageOperation::Transform(_)) {
        return if config.transforms.enabled {
            Ok(())
        } else {
            Err(RuntimeError::Disabled)
        };
    }
    let selected = backend(config, intent);
    if !config.backend(selected).enabled {
        return Err(RuntimeError::Disabled);
    }
    if matches!(
        quality(config, intent),
        Some(GenerationQuality::LegacyNumeric(_) | GenerationQuality::Auto)
    ) {
        return Err(RuntimeError::UnsupportedCapability);
    }
    if selected == BackendId::CodexCli {
        if quality(config, intent).is_some() {
            return Err(RuntimeError::UnsupportedCapability);
        }
        if !std::path::Path::new(config.codex.executable.as_str()).is_absolute()
            || !std::path::Path::new(config.codex.workdir.as_str()).is_absolute()
        {
            return Err(RuntimeError::InvalidConfiguration);
        }
    }
    let resolved_model = model(config, intent)?;
    if matches!(selected, BackendId::Fal | BackendId::Bfl) {
        api::check_model_slug(&resolved_model).map_err(api_error)?;
    } else if selected == BackendId::OpenAi {
        api::check_model_id(&resolved_model).map_err(api_error)?;
    }

    let dimensions = intent
        .output
        .generated()
        .ok_or(RuntimeError::InvalidRecord)?;
    if selected != BackendId::CodexCli {
        let width = dimensions.width_px();
        let height = dimensions.height_px();
        if !width.is_multiple_of(16)
            || !height.is_multiple_of(16)
            || width.max(height) > 3840
            || u64::from(width.max(height)) > u64::from(width.min(height)) * 3
            || !(655_360..=4_194_304).contains(&dimensions.pixel_count())
            || references(&intent.operation).len() > 4
        {
            return Err(RuntimeError::UnsupportedCapability);
        }
        if selected == BackendId::Bfl
            && (width != 1024
                || height != 1536
                || !references(&intent.operation).is_empty()
                || matches!(
                    intent.output.delivered().alpha(),
                    AlphaHandling::PreserveAlpha
                ))
        {
            return Err(RuntimeError::UnsupportedCapability);
        }
    }
    Ok(())
}

pub(in crate::runtime) struct PinnedCredentials {
    backend: BackendId,
    account: crate::AccountHandle,
    secret: Option<String>,
    quota: Option<std::sync::Arc<super::super::QuotaRegistry>>,
    quota_identity: Option<[u8; 32]>,
}
impl ImageCredentials for PinnedCredentials {
    fn quota_registry(&self) -> Option<std::sync::Arc<super::super::QuotaRegistry>> {
        self.quota.clone()
    }
    fn quota_identity(
        &self,
        backend: BackendId,
        account: &crate::AccountHandle,
    ) -> Option<[u8; 32]> {
        if backend == self.backend && *account == self.account {
            self.quota_identity
        } else {
            None
        }
    }
    fn credential(
        &self,
        backend: BackendId,
        account: &crate::AccountHandle,
    ) -> Result<String, RuntimeError> {
        if backend != self.backend || *account != self.account {
            return Err(RuntimeError::InvalidRecord);
        }
        self.secret
            .clone()
            .ok_or(RuntimeError::UnsupportedCapability)
    }
}

pub(in crate::runtime) fn pin_credentials<K: ImageCredentials>(
    config: &ImageConfig,
    intent: &DecodedIntent,
    credentials: &K,
) -> Result<PinnedCredentials, RuntimeError> {
    let backend = backend(config, intent);
    let gate = config.backend(backend);
    let account = account(config, intent);
    let secret = if matches!(intent.operation, ImageOperation::Transform(_))
        || backend == BackendId::CodexCli
    {
        None
    } else {
        let secret = credentials.credential(backend, &account)?;
        api::check_credential(&secret).map_err(api_error)?;
        if let Some(endpoint) = &gate.endpoint {
            api::check_endpoint_url(endpoint.as_str()).map_err(api_error)?;
        }
        Some(secret)
    };
    let quota_identity = credentials.quota_identity(backend, &account);
    Ok(PinnedCredentials {
        backend,
        account,
        secret,
        quota: credentials.quota_registry(),
        quota_identity,
    })
}

pub(in crate::runtime) fn pin_backend_credentials(
    backend: BackendId,
    account: &crate::AccountHandle,
    credentials: &impl ImageCredentials,
) -> Result<PinnedCredentials, RuntimeError> {
    let secret = credentials.credential(backend, account)?;
    api::check_credential(&secret).map_err(api_error)?;
    Ok(PinnedCredentials {
        backend,
        account: account.clone(),
        secret: Some(secret),
        quota: credentials.quota_registry(),
        quota_identity: credentials.quota_identity(backend, account),
    })
}

pub(in crate::runtime) fn admit_image_quota(
    config: &ImageConfig,
    intent: &DecodedIntent,
    policy: crate::config::QuotaSettings,
    credentials: &PinnedCredentials,
) -> Result<Option<super::super::quota::QuotaAdmission>, RuntimeError> {
    let Some(secret) = credentials.secret.as_deref() else {
        return Ok(None);
    };
    let endpoint = config
        .backend(credentials.backend)
        .endpoint
        .as_ref()
        .map_or(
            match credentials.backend {
                BackendId::OpenAi => api::openai::LIVE_ENDPOINT,
                BackendId::Fal => api::fal::QUEUE_ORIGIN,
                BackendId::Bfl => api::bfl::LIVE_BFL_ORIGIN,
                BackendId::CodexCli => return Ok(None),
            },
            |endpoint| endpoint.as_str(),
        );
    if matches!(intent.operation, ImageOperation::Transform(_)) {
        return Ok(None);
    }
    super::super::quota_gate::admit(
        credentials,
        policy,
        endpoint,
        secret,
        credentials.quota_identity.as_ref(),
    )
}

pub(in crate::runtime) struct ResolvedInputs {
    pub images: Vec<(SourceRef, Vec<u8>)>,
    pub receipts: Vec<SourceReceipt>,
    pub analysis: Option<crate::ImageAnalysisObservation>,
}

pub(in crate::runtime) async fn resolve_inputs<S: ImageSources>(
    intent: &DecodedIntent,
    sources: &S,
) -> Result<ResolvedInputs, RuntimeError> {
    let references = references(&intent.operation);
    let mut images = Vec::with_capacity(references.len());
    let mut receipts = Vec::with_capacity(references.len());
    for pin in &references {
        let source = sources.read_source(&intent.owner, pin).await?;
        if source.receipt.pin != **pin
            || <[u8; 32]>::from(Sha256::digest(&source.bytes)) != *pin.digest.as_bytes()
        {
            return Err(RuntimeError::SourceDenied);
        }
        images.push(((*pin).clone(), source.bytes));
        receipts.push(source.receipt);
    }
    let analysis = if let ImageOperation::Transform(crate::TransformSpec {
        source:
            TransformSource::SegmentationMask {
                analyzed,
                segmentation,
                ..
            },
        ..
    }) = &intent.operation
    {
        if segmentation.owner != intent.owner {
            return Err(RuntimeError::SourceDenied);
        }
        let observation = sources.read_analysis(&intent.owner, segmentation).await?;
        let crate::ImageAnalysisResult::Segmentation { source, .. } = &observation.result else {
            return Err(RuntimeError::SourceDenied);
        };
        if source != analyzed {
            return Err(RuntimeError::SourceDenied);
        }
        Some(observation)
    } else {
        None
    };
    Ok(ResolvedInputs {
        images,
        receipts,
        analysis,
    })
}

pub(in crate::runtime) fn references(operation: &ImageOperation) -> Vec<&SourceRef> {
    let mut pins = Vec::new();
    match operation {
        ImageOperation::Generate(spec) => pins.extend(&spec.references),
        ImageOperation::Edit(spec) => {
            pins.push(&spec.base);
            pins.extend(&spec.references);
        }
        ImageOperation::Transform(spec) => {
            match &spec.source {
                TransformSource::Image(pin) => pins.push(pin),
                TransformSource::SegmentationMask { analyzed, .. } => pins.push(analyzed),
                TransformSource::Coverage(coverage) => {
                    pins.push(&coverage.coverage);
                    pins.push(&coverage.analyzed);
                }
                TransformSource::Canvas(_) => {}
            }
            for step in &spec.steps {
                match step {
                    ImageTransform::Mask(mask) => match mask.source() {
                        crate::MaskSource::Asset(pin) => pins.push(pin),
                        crate::MaskSource::Coverage(coverage) => {
                            pins.push(&coverage.coverage);
                            pins.push(&coverage.analyzed);
                        }
                    },
                    ImageTransform::Composite(layers) => {
                        pins.extend(layers.iter().map(|layer| layer.source()))
                    }
                    _ => {}
                }
            }
        }
    }
    pins
}
