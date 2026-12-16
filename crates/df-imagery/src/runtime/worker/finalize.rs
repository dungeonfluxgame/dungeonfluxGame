//! Durable stage completion and executable recipe freezing for the native worker.

use sha2::Digest;

use df_assets::{ImageAlphaRequirement, ImageIntent, MediaRecipeRequest, MediaRequestKey};

use super::super::{dispatch, ports::*};
use super::NativeImageRuntime;
use crate::cost::ImageCostProjection;
use crate::execution::*;
use crate::intent_codec::DecodedIntent;
use crate::publication::FrozenOutput;
use crate::{
    AlphaHandling, FreezeCommand, FreezeOutcome, ImageConfig, ImageJob, ImageJournal,
    ImageOperation, ServiceClock,
};

impl<J, E, S, P, F, C, I, K, B, T, Q, U> NativeImageRuntime<J, E, S, P, F, C, I, K, B, T, Q, U>
where
    J: ImageJournal,
    E: ImageExecutionJournal,
    S: ImageSources,
    P: ImagePublisher,
    F: ImageDispatchAdmission,
    C: ServiceClock,
    I: RuntimeIds,
    K: ImageCredentials,
    B: ImageCostProjection,
    T: ImageRuntimeTelemetry,
    Q: ImageRuntimeCostPolicy,
    U: ImageUsageJournal,
{
    pub(in crate::runtime) async fn complete(
        &self,
        context: &PublicationContext,
        outcome: CompletionOutcome,
    ) -> Result<(), RuntimeError> {
        let stage_outcome = match &outcome {
            CompletionOutcome::Succeeded { .. } => crate::telemetry::StageOutcome::OutputStored,
            CompletionOutcome::Candidate { .. } => crate::telemetry::StageOutcome::Candidate,
            CompletionOutcome::Decision { .. } => crate::telemetry::StageOutcome::Decision,
            CompletionOutcome::Unusable { .. } => crate::telemetry::StageOutcome::Unusable,
            CompletionOutcome::Failed { .. } => crate::telemetry::StageOutcome::Failed,
            CompletionOutcome::Unknown
            | CompletionOutcome::UnknownWithCause { .. }
            | CompletionOutcome::Declined { .. } => crate::telemetry::StageOutcome::Unknown,
        };
        self.execution
            .complete(
                &CompleteCommand::new(
                    StageClaim {
                        scope: StageScope {
                            owner: context.job.owner.clone(),
                            job: context.job.job,
                            stage: context.stage.stage,
                        },
                        token: context.claim,
                        generation: context.stage.claim_generation,
                    },
                    context.dispatch,
                    outcome,
                    self.clock.now_ms(),
                )
                .map_err(|_| RuntimeError::InvalidRecord)?,
            )
            .await
            .map_err(|error| {
                if matches!(
                    error,
                    ExecutionError::Superseded
                        | ExecutionError::LostClaim
                        | ExecutionError::Stale { .. }
                        | ExecutionError::Retired
                        | ExecutionError::OutputSealed
                ) {
                    self.emit(
                        crate::telemetry::EventKind::StaleCompletion,
                        &context.job,
                        &context.stage,
                        Some(context.dispatch),
                    );
                }
                RuntimeError::Execution(error)
            })?;
        let mut event = crate::telemetry::ImageEvent::new(
            crate::telemetry::EventKind::StageCompleted,
            self.event_context(&context.job, &context.stage, Some(context.dispatch)),
        );
        event.measurements.stage_outcome = Some(stage_outcome);
        event.measurements.supplier_dispatched =
            Some(context.stage.kind != StageKind::LocalTransform);
        self.telemetry.observe(event);
        Ok(())
    }

    pub(super) async fn freeze(
        &self,
        job: ImageJob,
        intent: &DecodedIntent,
        config: &ImageConfig,
        classification: Option<&DecisionObservation>,
        analysis: Option<&crate::ImageAnalysisObservation>,
    ) -> Result<ImageJob, RuntimeError> {
        let delivered = intent.output.delivered();
        let dimensions = delivered.dimensions();
        let output = ImageIntent::new(
            delivered.encoding().format().mime(),
            dimensions.width_px(),
            dimensions.height_px(),
            if matches!(delivered.alpha(), AlphaHandling::PreserveAlpha) {
                ImageAlphaRequirement::Preserve
            } else {
                ImageAlphaRequirement::Opaque
            },
        )
        .map_err(|_| RuntimeError::InvalidRecord)?;
        let mut plan = b"df-imagery/native-recipe-v1".to_vec();
        for bytes in [job.intent.bytes(), job.config.bytes()] {
            let length = u32::try_from(bytes.len()).map_err(|_| RuntimeError::InvalidRecord)?;
            plan.extend_from_slice(&length.to_be_bytes());
            plan.extend_from_slice(bytes);
        }
        if let Some(analysis) = analysis {
            let retained = crate::service::analysis_codec::encode_result(
                &analysis.result,
                crate::service::PROTOCOL_MAX_SNAPSHOT_BYTES,
            )
            .map_err(|_| RuntimeError::InvalidRecord)?;
            plan.extend_from_slice(b"segmentation-mask-dependency-v1");
            plan.extend_from_slice(&analysis.job_revision.to_be_bytes());
            plan.extend_from_slice(&<[u8; 32]>::from(sha2::Sha256::digest(&retained)));
        }
        let resolved_model = dispatch::model(config, intent)?;
        for bytes in [
            dispatch::backend(config, intent).key().as_bytes(),
            resolved_model.as_bytes(),
            crate::raster::webp_lossy::WEBP_ENCODER_SOURCE.as_bytes(),
        ] {
            let length = u32::try_from(bytes.len()).map_err(|_| RuntimeError::InvalidRecord)?;
            plan.extend_from_slice(&length.to_be_bytes());
            plan.extend_from_slice(bytes);
        }
        for revision in [
            crate::backends::codex_cli::ADAPTER_REVISION,
            crate::raster::color::RASTER_COLOR_REV,
            crate::raster::webp_lossy::WEBP_ENCODER_REVISION,
        ] {
            plan.extend_from_slice(&revision.to_be_bytes());
        }
        let selected_text = match &intent.operation {
            ImageOperation::Generate(spec) => spec.prompt.text(),
            ImageOperation::Edit(spec) => spec.prompt.text(),
            ImageOperation::Transform(_) => "",
        };
        let moderation = match dispatch::moderation(config, intent) {
            crate::backends::api::ImageModeration::Auto => "auto",
            crate::backends::api::ImageModeration::Medium => "medium",
            crate::backends::api::ImageModeration::Low => "low",
        };
        let rating = intent
            .operation
            .pipeline()
            .map(|pipeline| match pipeline.rating {
                crate::ImageContentRating::Restrained => "restrained",
                crate::ImageContentRating::Mature => "mature",
            });
        let selected = serde_json::json!({
            "text": selected_text,
            "account": dispatch::account(config, intent).as_str(),
            "moderation": moderation,
            "rating": rating,
        })
        .to_string();
        plan.extend_from_slice(
            &(u32::try_from(selected.len()).map_err(|_| RuntimeError::InvalidRecord)?)
                .to_be_bytes(),
        );
        plan.extend_from_slice(selected.as_bytes());
        if let Some(classification) = classification {
            plan.extend_from_slice(b"classification-v1");
            plan.extend_from_slice(classification.scope.stage.as_bytes());
            plan.extend_from_slice(classification.scope.dispatch.as_bytes());
            plan.extend_from_slice(&classification.observation_version.to_be_bytes());
            plan.extend_from_slice(&classification.receipt.usage_revision.to_be_bytes());
            plan.extend_from_slice(
                &u32::try_from(classification.payload().len())
                    .map_err(|_| RuntimeError::InvalidRecord)?
                    .to_be_bytes(),
            );
            plan.extend_from_slice(classification.payload());
        }
        let recipe = FrozenOutput::new(output, None, plan)
            .map_err(RuntimeError::Publication)?
            .snapshot()
            .map_err(RuntimeError::Publication)?;
        let owner = crate::lower_hex(&crate::owner_scope_bytes(&job.owner));
        let model = dispatch::model(config, intent)?;
        let key = MediaRequestKey::derive_recipe(&MediaRecipeRequest {
            operation_kind: "native",
            purpose: intent.purpose.purpose.key(),
            owner_scope: &owner,
            backend_profile: dispatch::backend(config, intent).key(),
            model: &model,
            quality: "frozen-config",
            rating: "auto",
            width_px: dimensions.width_px(),
            height_px: dimensions.height_px(),
            output_format: delivered.encoding().format().key(),
            alpha_policy: "frozen-output",
            template_revision: 1,
            route_revision: 1,
            acceptance_revision: 1,
            executor_revision: 1,
            source_binding: None,
            references: &[],
            prompt: "",
            pipeline_bytes: recipe.bytes(),
            regeneration_nonce: None,
            audience: &intent.audience,
        })
        .map_err(|_| RuntimeError::InvalidRecord)?;
        // Election semantics remove only the explicit run fence. The actual executable plan stays
        // complete.
        let key = crate::service::artifact_recipe::retained_campaign_artifact_recipe(
            &job.intent,
            &job.config,
        )
        .map_err(RuntimeError::Journal)?
        .map_or(key, |artifact| artifact.key);
        if job.recipe.as_ref() == Some(&recipe) && job.resolved_key == Some(key) {
            return Ok(job);
        }
        let frozen = self
            .journal
            .freeze_recipe(&FreezeCommand {
                owner: job.owner.clone(),
                job: job.job,
                expected_revision: job.revision,
                key,
                recipe,
                now_ms: self.clock.now_ms(),
            })
            .await
            .map_err(RuntimeError::Journal)?;
        match frozen {
            FreezeOutcome::Frozen { job } | FreezeOutcome::AlreadyFrozen { job } => Ok(job),
        }
    }
}
