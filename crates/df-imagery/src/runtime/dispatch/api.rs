//! HTTP supplier execution, alpha extraction, checkpoint persistence, and API failure mapping.

use std::time::Instant;

use super::super::ports::*;
use super::{
    DispatchFailure, DispatchInput, ExecutedImage, ObservedDispatchUsage, ResolvedInputs, account,
    backend, model, moderation, prompt, quality, unit,
};
use crate::backends::api::{
    self, ApiError, ImageBackground, ImageEdit, ImageEditModel, ImageFormat, ImageQuality,
    OperationalBounds, ReferenceImage,
};
use crate::backends::api::{
    bfl::{BflConfig, BflExecutor, BflPortraitCheckpoint},
    fal::{FalAlphaCheckpoint, FalConfig, FalExecutor, FalGenerationCheckpoint},
    openai::{OpenAiConfig, OpenAiExecutor},
};
use crate::execution::{ImageExecutionJournal, SupplierCheckpoint, SupplierReport};
use crate::{AlphaHandling, BackendId, GenerationQuality, ImageOperation, OutputFormat, SourceRef};

pub(in crate::runtime) async fn execute_api<E: ImageExecutionJournal, K: ImageCredentials>(
    input: DispatchInput<'_>,
    journal: &E,
    retained: ResolvedInputs,
    credentials: &K,
) -> Result<ExecutedImage, DispatchFailure> {
    let analysis = retained.analysis;
    let retained = retained.images;
    let DispatchInput {
        context,
        intent,
        config,
        codex_home: _,
        timeout,
        resume,
        telemetry,
        event_context,
    } = input;
    let started = Instant::now();
    let remaining = || timeout.saturating_sub(started.elapsed());
    if let ImageOperation::Transform(spec) = &intent.operation {
        let spec = spec.clone();
        let output = intent.output.delivered();
        let limits = config.request_limits;
        let transforms = config.transforms;
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or(RuntimeError::Expired)?;
        let result = tokio::task::spawn_blocking(move || {
            let resolve = |source: &SourceRef| {
                retained
                    .iter()
                    .find(|(pin, _)| pin == source)
                    .map(|(_, bytes)| bytes.clone())
                    .ok_or(crate::raster::RasterError::ResolveFailed)
            };
            let cancel = || {
                if Instant::now() < deadline {
                    Ok(())
                } else {
                    Err(crate::raster::RasterError::Cancelled)
                }
            };
            if let Some(analysis) = analysis {
                crate::raster::execute_segmentation_mask(
                    &spec,
                    &output,
                    &limits,
                    &transforms,
                    &analysis.result,
                    &resolve,
                    &cancel,
                )
            } else {
                crate::raster::execute_transform(
                    &spec,
                    &output,
                    &limits,
                    &transforms,
                    &resolve,
                    &cancel,
                )
            }
        })
        .await
        .map_err(|_| RuntimeError::WorkerFailed)?
        .map_err(|_| RuntimeError::UnsupportedCapability)?;
        return Ok(ExecutedImage {
            bytes: result.bytes,
            units: Vec::new(),
            evidence: crate::cost::UsageEvidence::Estimated,
        });
    }
    let selected = backend(config, intent);
    if selected == BackendId::CodexCli {
        if resume {
            return Err(RuntimeError::ProviderUnknown.into());
        }
        return Err(RuntimeError::InvalidRecord.into());
    }
    let credential = credentials.credential(selected, &account(config, intent))?;
    let api_references = retained
        .iter()
        .map(|(_, bytes)| {
            let format = match image::guess_format(bytes) {
                Ok(image::ImageFormat::Png) => ImageFormat::Png,
                Ok(image::ImageFormat::Jpeg) => ImageFormat::Jpeg,
                Ok(image::ImageFormat::WebP) => ImageFormat::Webp,
                _ => return Err(RuntimeError::SourceDenied.into()),
            };
            Ok(ReferenceImage { format, bytes })
        })
        .collect::<Result<Vec<_>, DispatchFailure>>()?;
    let prompt = prompt(intent)?;
    let dimensions = intent
        .output
        .generated()
        .ok_or(RuntimeError::InvalidRecord)?;
    let output = match intent.output.delivered().encoding().format() {
        OutputFormat::Png => ImageFormat::Png,
        OutputFormat::Jpeg => ImageFormat::Jpeg,
        OutputFormat::WebP => ImageFormat::Webp,
    };
    let edit = ImageEdit {
        model: if selected == BackendId::OpenAi {
            ImageEditModel::parse_model_id(&model(config, intent)?).map_err(api_error)?
        } else {
            ImageEditModel::Custom(model(config, intent)?)
        },
        prompt: prompt.text(),
        references: &api_references,
        width: dimensions.width_px(),
        height: dimensions.height_px(),
        quality: match quality(config, intent) {
            Some(GenerationQuality::Low) => ImageQuality::Low,
            Some(GenerationQuality::High) => ImageQuality::High,
            _ => ImageQuality::Medium,
        },
        background: if matches!(
            intent.output.delivered().alpha(),
            AlphaHandling::PreserveAlpha
        ) {
            ImageBackground::Transparent
        } else {
            ImageBackground::Opaque
        },
        output,
        moderation: moderation(config, intent),
    };
    let gate = config.backend(selected);
    let bounds = OperationalBounds::compatibility_defaults();
    let units;
    let evidence;
    let bytes = match selected {
        BackendId::OpenAi => {
            if resume {
                return Err(RuntimeError::ProviderUnknown.into());
            }
            let endpoint = if let Some(base) = &gate.endpoint {
                let base = base.as_str().trim_end_matches('/');
                OpenAiConfig::operator(
                    &format!("{base}/v1/images/edits"),
                    &format!("{base}/v1/images/generations"),
                )
                .map_err(api_error)?
            } else {
                OpenAiConfig::live()
            };
            let image = OpenAiExecutor::new(endpoint, &credential, bounds, timeout)
                .map_err(api_error)?
                .edit_observed(&edit, timeout)
                .await
                .map_err(openai_failure)?;
            evidence = if image.usage == api::ImageUsage::default() {
                crate::cost::UsageEvidence::Estimated
            } else {
                crate::cost::UsageEvidence::Reported
            };
            units = if image.usage == api::ImageUsage::default() {
                Vec::new()
            } else {
                vec![
                    unit("text_input", image.usage.text_input_tokens),
                    unit("image_input", image.usage.image_input_tokens),
                    unit("image_output", image.usage.output_tokens),
                ]
            };
            image.bytes
        }
        BackendId::Fal => {
            let endpoint = if let Some(base) = &gate.endpoint {
                FalConfig::operator(base.as_str()).map_err(api_error)?
            } else {
                FalConfig::live()
            };
            let endpoint = endpoint
                .with_models(
                    &model(config, intent)?,
                    &model(config, intent)?,
                    gate.alpha_model
                        .as_ref()
                        .map_or(api::fal::BACKGROUND_REMOVAL, |name| name.as_str()),
                )
                .map_err(api_error)?;
            let executor =
                FalExecutor::new(endpoint, &credential, bounds, timeout).map_err(api_error)?;
            let checkpoint = if resume {
                let stored = journal
                    .read_supplier_checkpoint(
                        &context.job.owner,
                        &context.job.job,
                        &context.stage.stage,
                        &context.dispatch,
                    )
                    .await
                    .map_err(RuntimeError::Execution)?
                    .ok_or(RuntimeError::ProviderUnknown)?;
                FalGenerationCheckpoint::decode(
                    std::str::from_utf8(&stored.checkpoint_bytes)
                        .map_err(|_| RuntimeError::InvalidRecord)?,
                )
                .map_err(api_error)?
            } else {
                let checkpoint = executor
                    .submit_generation_observed(&edit, remaining())
                    .await
                    .map_err(api_failure)?;
                persist_supplier(
                    context,
                    journal,
                    &checkpoint.origin,
                    &checkpoint.endpoint,
                    &checkpoint.request_id,
                    checkpoint.encode(),
                )
                .await?;
                telemetry.observe(crate::telemetry::ImageEvent::new(
                    crate::telemetry::EventKind::SupplierCheckpointed,
                    event_context.clone(),
                ));
                checkpoint
            };
            let (bytes, _, _) = executor
                .resume_generation_observed(&checkpoint, remaining())
                .await
                .map_err(api_failure)?;
            units = vec![unit("images", 1)];
            evidence = crate::cost::UsageEvidence::Estimated;
            bytes
        }
        BackendId::Bfl => {
            let endpoint = if let Some(base) = &gate.endpoint {
                BflConfig::operator(base.as_str()).map_err(api_error)?
            } else {
                BflConfig::live()
            };
            let endpoint = endpoint
                .with_route(&model(config, intent)?)
                .map_err(api_error)?;
            let executor =
                BflExecutor::new(endpoint, &credential, bounds, timeout).map_err(api_error)?;
            let checkpoint = if resume {
                let stored = journal
                    .read_supplier_checkpoint(
                        &context.job.owner,
                        &context.job.job,
                        &context.stage.stage,
                        &context.dispatch,
                    )
                    .await
                    .map_err(RuntimeError::Execution)?
                    .ok_or(RuntimeError::ProviderUnknown)?;
                BflPortraitCheckpoint::decode(
                    std::str::from_utf8(&stored.checkpoint_bytes)
                        .map_err(|_| RuntimeError::InvalidRecord)?,
                )
                .map_err(api_error)?
            } else {
                let checkpoint = executor
                    .submit_portrait_observed(&edit, remaining())
                    .await
                    .map_err(api_failure)?;
                persist_supplier(
                    context,
                    journal,
                    &checkpoint.origin,
                    &checkpoint.model_route,
                    &checkpoint.request_id,
                    checkpoint.encode(),
                )
                .await?;
                telemetry.observe(crate::telemetry::ImageEvent::new(
                    crate::telemetry::EventKind::SupplierCheckpointed,
                    event_context.clone(),
                ));
                checkpoint
            };
            let image = executor
                .resume_portrait_diagnosed(&checkpoint, remaining())
                .await
                .map_err(|failure| {
                    let mut event = crate::telemetry::ImageEvent::new(
                        crate::telemetry::EventKind::Failed,
                        event_context.clone(),
                    )
                    .failed(crate::telemetry::FailureKind::ProviderUnknown);
                    event.measurements.provider_step = Some(match failure.stage {
                        "submit" => crate::telemetry::ProviderStep::Submit,
                        "poll" => crate::telemetry::ProviderStep::Poll,
                        "delivery" => crate::telemetry::ProviderStep::Delivery,
                        "download" => crate::telemetry::ProviderStep::Download,
                        "validate" => crate::telemetry::ProviderStep::Validate,
                        _ => crate::telemetry::ProviderStep::Unknown,
                    });
                    event.measurements.provider_status = failure.http_status;
                    event.measurements.delivery_identified = Some(failure.delivery_host.is_some());
                    event.measurements.admission_refused = Some(failure.admission_reason.is_some());
                    telemetry.observe(event);
                    api_failure(*failure.observation)
                })?;
            let credits = image
                .credits
                .as_deref()
                .and_then(|text| text.parse::<u64>().ok());
            units = credits.map_or_else(Vec::new, |credits| vec![unit("credits", credits)]);
            evidence = if credits.is_some() {
                crate::cost::UsageEvidence::Reported
            } else {
                crate::cost::UsageEvidence::Estimated
            };
            image.image.bytes
        }
        BackendId::CodexCli => return Err(RuntimeError::InvalidRecord.into()),
    };
    Ok(ExecutedImage {
        bytes,
        units,
        evidence,
    })
}

pub(in crate::runtime) async fn execute_alpha<E: ImageExecutionJournal, K: ImageCredentials>(
    input: DispatchInput<'_>,
    journal: &E,
    source: Option<Vec<u8>>,
    credentials: &K,
) -> Result<ExecutedImage, DispatchFailure> {
    execute_alpha_inner(input, journal, source, credentials).await
}

async fn execute_alpha_inner<E: ImageExecutionJournal, K: ImageCredentials>(
    input: DispatchInput<'_>,
    journal: &E,
    source: Option<Vec<u8>>,
    credentials: &K,
) -> Result<ExecutedImage, DispatchFailure> {
    let config = input.config;
    let context = input.context;
    let gate = config.backend(BackendId::Fal);
    if !gate.enabled {
        return Err(RuntimeError::Disabled.into());
    }
    let credential = credentials.credential(BackendId::Fal, &gate.account)?;
    let endpoint = if let Some(endpoint) = &gate.endpoint {
        FalConfig::operator(endpoint.as_str()).map_err(api_error)?
    } else {
        FalConfig::live()
    };
    let endpoint = endpoint
        .with_models(
            api::fal::FLUX_ULTRA,
            api::fal::FLUX_KONTEXT_MULTI,
            gate.alpha_model
                .as_ref()
                .map_or(api::fal::BACKGROUND_REMOVAL, |name| name.as_str()),
        )
        .map_err(api_error)?;
    let executor = FalExecutor::new(
        endpoint,
        &credential,
        OperationalBounds::compatibility_defaults(),
        input.timeout,
    )
    .map_err(api_error)?;
    let started = Instant::now();
    let remaining = || input.timeout.saturating_sub(started.elapsed());
    let checkpoint = if input.resume {
        let stored = journal
            .read_supplier_checkpoint(
                &context.job.owner,
                &context.job.job,
                &context.stage.stage,
                &context.dispatch,
            )
            .await
            .map_err(RuntimeError::Execution)?
            .ok_or(RuntimeError::ProviderUnknown)?;
        FalAlphaCheckpoint::decode(
            std::str::from_utf8(&stored.checkpoint_bytes)
                .map_err(|_| RuntimeError::InvalidRecord)?,
        )
        .map_err(api_error)?
    } else {
        let source = source.as_deref().ok_or(RuntimeError::InvalidRecord)?;
        let format = match image::guess_format(source) {
            Ok(image::ImageFormat::Png) => ImageFormat::Png,
            Ok(image::ImageFormat::Jpeg) => ImageFormat::Jpeg,
            Ok(image::ImageFormat::WebP) => ImageFormat::Webp,
            _ => return Err(RuntimeError::InvalidRecord.into()),
        };
        let checkpoint = executor
            .submit_alpha_removal_observed(source, format, remaining())
            .await
            .map_err(api_failure)?;
        persist_supplier(
            context,
            journal,
            &checkpoint.origin,
            &checkpoint.endpoint,
            &checkpoint.request_id,
            checkpoint.encode(),
        )
        .await?;
        input.telemetry.observe(crate::telemetry::ImageEvent::new(
            crate::telemetry::EventKind::SupplierCheckpointed,
            input.event_context.clone(),
        ));
        checkpoint
    };
    let (bytes, _, _receipt) = executor
        .resume_alpha_removal_observed(&checkpoint, remaining())
        .await
        .map_err(api_failure)?;
    Ok(ExecutedImage {
        bytes,
        units: vec![unit("images", 1)],
        evidence: crate::cost::UsageEvidence::Estimated,
    })
}

async fn persist_supplier<E: ImageExecutionJournal>(
    context: &PublicationContext,
    journal: &E,
    origin: &str,
    model: &str,
    request: &str,
    encoded: String,
) -> Result<(), RuntimeError> {
    let checkpoint = SupplierCheckpoint::new(
        crate::execution::ExecutionScope {
            owner: context.job.owner.clone(),
            job: context.job.job,
            stage: context.stage.stage,
            dispatch: context.dispatch,
        },
        crate::execution::SupplierResume {
            checkpoint_version: 1,
            origin: origin.to_owned(),
            model: model.to_owned(),
            checkpoint_bytes: encoded.into_bytes(),
        },
        context.now_ms,
    )
    .map_err(|_| RuntimeError::InvalidRecord)?;
    journal
        .record_supplier_checkpoint(&checkpoint)
        .await
        .map_err(RuntimeError::Execution)?;
    let report = SupplierReport::new(
        context.job.owner.clone(),
        context.job.job,
        context.stage.stage,
        context.dispatch,
        request.to_owned(),
        context.now_ms,
    )
    .map_err(|_| RuntimeError::InvalidRecord)?;
    journal
        .report_supplier(&report)
        .await
        .map_err(RuntimeError::Execution)?;
    Ok(())
}

fn api_failure(failure: api::ApiCallError) -> DispatchFailure {
    DispatchFailure {
        error: api_error(failure.error),
        usage: None,
        api: Some(Box::new(failure)),
    }
}

fn openai_failure(failure: api::ApiCallError) -> DispatchFailure {
    let mut observed = retain_api_failure(&failure);
    if let Some(usage) = failure
        .response
        .as_ref()
        .and_then(|response| api::openai::reported_image_usage(&response.body))
    {
        observed.evidence = crate::cost::UsageEvidence::Reported;
        observed.units = vec![
            unit("text_input", usage.text_input_tokens),
            unit("image_input", usage.image_input_tokens),
            unit("image_output", usage.output_tokens),
        ];
    }
    DispatchFailure {
        error: api_error(failure.error),
        usage: Some(observed),
        api: Some(Box::new(failure)),
    }
}

pub(in crate::runtime) fn retain_api_failure(failure: &api::ApiCallError) -> ObservedDispatchUsage {
    let contract = match failure.submission {
        api::SubmissionEvidence::RejectedSubmit(api::DeclineContract::OpenAiImages429V1) => {
            Some("openai-images-429-v1")
        }
        api::SubmissionEvidence::RejectedSubmit(api::DeclineContract::FalQueue429V1) => {
            Some("fal-queue-429-v1")
        }
        api::SubmissionEvidence::RejectedSubmit(api::DeclineContract::BflImages429V1) => {
            Some("bfl-images-429-v1")
        }
        _ => None,
    };
    let exchange = match failure.exchange {
        api::ApiExchange::Submit => "submit",
        api::ApiExchange::Poll => "poll",
        api::ApiExchange::Result => "result",
        api::ApiExchange::Delivery => "delivery",
    };
    let submission = match failure.submission {
        api::SubmissionEvidence::BeforeTransport => "before_transport",
        api::SubmissionEvidence::RejectedSubmit(_) => "rejected_submit",
        api::SubmissionEvidence::AcceptedJob => "accepted_job",
        api::SubmissionEvidence::Unknown => "unknown",
    };
    let response = failure.response.as_ref();
    let raw = serde_json::json!({
        "schema_revision": 2,
        "kind": "image-api-failure",
        "exchange": exchange,
        "submission": submission,
        "decline_contract": contract,
        "status": response.map(|response| response.status),
        "body": response.map(|response| &response.body),
        "transport_request_id": response
            .and_then(|response| response.transport_request_id.as_ref())
            .map(|id| id.as_str()),
        "retry_after_values": response.map(|response| response.retry_after.raw_values()),
    })
    .to_string()
    .into_bytes();
    ObservedDispatchUsage {
        raw,
        units: Vec::new(),
        evidence: crate::cost::UsageEvidence::Unknown,
    }
}

pub(in crate::runtime) fn api_error(error: ApiError) -> RuntimeError {
    match error {
        ApiError::QuotaExhausted => RuntimeError::SupplierQuotaExhausted,
        ApiError::RateLimited => RuntimeError::SupplierRateLimited,
        ApiError::Refused | ApiError::Unauthorized => RuntimeError::ProviderRefused,
        ApiError::InvalidRequest => RuntimeError::UnsupportedCapability,
        ApiError::Output => {
            RuntimeError::SupplierFailure(crate::execution::FailureCause::InvalidOutput)
        }
        ApiError::Provider(_) => {
            RuntimeError::SupplierFailure(crate::execution::FailureCause::Provider)
        }
        ApiError::Transport(api::NativeHttpCause::Deadline) => {
            RuntimeError::SupplierFailure(crate::execution::FailureCause::DeadlineExceeded)
        }
        ApiError::Transport(_) => {
            RuntimeError::SupplierFailure(crate::execution::FailureCause::TransportLost)
        }
    }
}
