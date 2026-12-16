//! Stage routing, durable claim preparation, and supplier execution for one queued attempt.

use std::time::{Duration, Instant};

use super::super::{dispatch, ports::*, retry::RetryState};
use super::NativeImageRuntime;
use crate::cost::{CostRoute, ImageCostProjection, UsageEvidence};
use crate::execution::*;
use crate::intent_codec::DecodedIntent;
use crate::publication::PublishedImage;
use crate::{
    ImageConfig, ImageJob, ImageJournal, ImageOperation, JobState, PolicyInput, ServiceClock,
};

struct StandardStage {
    job: ImageJob,
    stage: StageView,
    current: Option<DispatchView>,
    intent: DecodedIntent,
    config: ImageConfig,
}

enum StageRoute {
    Handled(Option<PublishedImage>),
    Standard(Box<StandardStage>),
}

struct ClaimedAttempt {
    context: PublicationContext,
    intent: DecodedIntent,
    config: ImageConfig,
    resolved_config: ImageConfig,
    is_local: bool,
    route: Option<CostRoute>,
    mode: DispatchMode,
    resume: bool,
    credentials: dispatch::PinnedCredentials,
    quota: Option<super::super::quota::QuotaPermit>,
}

enum ClaimedStage {
    Done(Option<PublishedImage>),
    Ready(Box<(ClaimedAttempt, dispatch::ResolvedInputs)>),
}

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
    pub(in crate::runtime) async fn run_queued_attempt(
        &self,
        job: ImageJob,
        stage: StageView,
        retry: &mut RetryState,
    ) -> Result<Option<PublishedImage>, RuntimeError> {
        let standard = match self.try_special_stage(job, stage).await? {
            StageRoute::Handled(result) => return Ok(result),
            StageRoute::Standard(standard) => *standard,
        };
        let (attempt, inputs) = match self.claim_standard_stage(standard, retry).await? {
            ClaimedStage::Done(result) => return Ok(result),
            ClaimedStage::Ready(ready) => *ready,
        };
        self.execute_claimed_attempt(attempt, inputs, retry).await
    }

    async fn try_special_stage(
        &self,
        job: ImageJob,
        stage: StageView,
    ) -> Result<StageRoute, RuntimeError> {
        if crate::service::analysis_codec::is_analysis_intent(job.intent.bytes()) {
            return Ok(StageRoute::Handled(
                Box::pin(self.run_standalone(job, stage)).await?,
            ));
        }
        let current = self
            .execution
            .read_current_dispatch(&job.owner, &job.job, &stage.stage)
            .await
            .map_err(RuntimeError::Execution)?;
        let intent = super::super::retained_intent(&job)?;
        let config = super::super::retained_config(&job)?;
        if intent.owner != job.owner {
            return Err(RuntimeError::InvalidRecord);
        }
        if stage.kind == StageKind::Classification {
            if current.is_some() {
                return Err(RuntimeError::ProviderUnknown);
            }
            self.require_analytic_admission(&intent)?;
            Box::pin(self.run_classification(job, stage, &intent, &config)).await?;
            return Ok(StageRoute::Handled(None));
        }
        if matches!(stage.kind, StageKind::Inspection | StageKind::Extraction) {
            self.require_analytic_admission(&intent)?;
            if current.is_some() {
                return Err(RuntimeError::ProviderUnknown);
            }
            let (resolved_config, _) = self.classified_config(&job, &stage, &config).await?;
            if stage.kind == StageKind::Inspection {
                Box::pin(self.run_inspection_stage(job, stage, &intent, &resolved_config)).await?;
            } else {
                Box::pin(self.run_extraction_stage(job, stage, &intent, &resolved_config)).await?;
            }
            return Ok(StageRoute::Handled(None));
        }
        if stage.kind == StageKind::LocalTransform && super::super::requires_final_selection(&job)?
        {
            return Ok(StageRoute::Handled(Some(
                Box::pin(self.run_final_stage(job, stage, &intent, &config)).await?,
            )));
        }
        Ok(StageRoute::Standard(Box::new(StandardStage {
            job,
            stage,
            current,
            intent,
            config,
        })))
    }

    async fn claim_standard_stage(
        &self,
        standard: StandardStage,
        retry: &mut RetryState,
    ) -> Result<ClaimedStage, RuntimeError> {
        let StandardStage {
            job,
            stage,
            current,
            intent,
            config,
        } = standard;
        let (resolved_config, classification) =
            self.classified_config(&job, &stage, &config).await?;
        let intent = self
            .execution_intent(&job, &stage, &intent, classification.as_ref())
            .await?;
        let is_local = matches!(intent.operation, ImageOperation::Transform(_));
        let policy = PolicyInput::new(
            intent.purpose.purpose,
            dispatch::backend(&resolved_config, &intent),
            intent.execution,
            !is_local,
            true,
            false,
        );
        let recovering = current.as_ref().is_some_and(|dispatch| {
            matches!(
                dispatch.state,
                DispatchState::Sent | DispatchState::Unknown | DispatchState::Succeeded
            )
        });
        if !recovering {
            self.require_policy_admission(&policy)?;
            dispatch::preflight(&resolved_config, &intent)?;
            if job.state == JobState::Retired {
                return Err(RuntimeError::Cancelled);
            }
        }
        let inputs = dispatch::resolve_inputs(&intent, &self.sources).await?;
        let credentials = match retry.credentials.take() {
            Some(credentials) => credentials,
            None => dispatch::pin_credentials(&resolved_config, &intent, &self.credentials)?,
        };
        let quota = if recovering || retry.quota.is_some() {
            None
        } else {
            dispatch::admit_image_quota(
                &resolved_config,
                &intent,
                self.settings.config.quota,
                &credentials,
            )?
        };
        let now_ms = self.clock.now_ms();
        let lease_ms =
            super::super::lease::claim_lease_ms(&config, job.absolute_deadline_ms, now_ms)?;
        let claim = ClaimToken::from_bytes(&self.ids.next_bytes())
            .map_err(|_| RuntimeError::InvalidRecord)?;
        let stage = self
            .execution
            .claim(
                &ClaimCommand::new(
                    job.owner.clone(),
                    job.job,
                    stage.stage,
                    self.settings.active_config_revision,
                    claim,
                    lease_ms,
                    now_ms,
                )
                .map_err(|_| RuntimeError::InvalidRecord)?,
            )
            .await
            .map_err(RuntimeError::Execution)?;
        self.emit(crate::telemetry::EventKind::Claimed, &job, &stage, None);
        let quota = match retry.quota.take() {
            Some(permit) => Some(permit),
            None => super::super::quota_gate::claim(quota)?,
        };
        let job = self
            .journal
            .read_job(&job.owner, job.job)
            .await
            .map_err(RuntimeError::Journal)?
            .ok_or(RuntimeError::InvalidRecord)?;
        let job = if job.recipe.is_none() {
            self.freeze(
                job,
                &intent,
                &resolved_config,
                classification.as_ref(),
                inputs.analysis.as_ref(),
            )
            .await?
        } else {
            job
        };
        let route = if is_local {
            None
        } else {
            let mut basis = super::super::retained_cost_basis(&job, &resolved_config, stage.kind)?;
            let prompt_bytes = match &intent.operation {
                ImageOperation::Generate(spec) => spec.prompt.text().len(),
                ImageOperation::Edit(spec) => spec.prompt.text().len(),
                ImageOperation::Transform(_) => 0,
            };
            basis.prompt_bytes =
                u64::try_from(prompt_bytes).map_err(|_| RuntimeError::InvalidRecord)?;
            Some(
                self.cost_policy
                    .stage_route(&job, &resolved_config, &basis)?,
            )
        };
        // A successful retry claim proves the selected decline marker; it is not a resume.
        let retrying = current
            .as_ref()
            .is_some_and(|current| current.state == DispatchState::Declined);
        let current = current.filter(|current| current.state != DispatchState::Declined);
        let (dispatch, mode, resume) = if let Some(current) = current {
            match current.state {
                DispatchState::Sent | DispatchState::Unknown => (
                    current.dispatch,
                    current
                        .finance
                        .map_or(DispatchMode::Local, DispatchMode::Hosted),
                    true,
                ),
                DispatchState::Succeeded => {
                    let context = PublicationContext {
                        job,
                        stage,
                        dispatch: current.dispatch,
                        claim,
                        now_ms,
                        usage_revision: current.usage_revision,
                        recovery: None,
                    };
                    return Ok(ClaimedStage::Done(Some(
                        self.publish_output(&context).await?,
                    )));
                }
                // Prepared without a retained egress acknowledgement is recovered conservatively.
                DispatchState::Prepared => return Err(RuntimeError::ProviderUnknown),
                DispatchState::Failed | DispatchState::Released | DispatchState::Declined => {
                    return Ok(ClaimedStage::Done(None));
                }
            }
        } else {
            let dispatch = DispatchId::from_bytes(&self.ids.next_bytes())
                .map_err(|_| RuntimeError::InvalidRecord)?;
            let admission = DispatchAdmission {
                job: &job,
                stage: &stage,
                dispatch,
                claim,
                config: &config,
                quote: route.as_ref(),
                sources: &inputs.receipts,
            };
            let Some(mode) = self.admit_fresh_dispatch(&admission, retrying).await? else {
                return Ok(ClaimedStage::Done(None));
            };
            (dispatch, mode, false)
        };
        let context = PublicationContext {
            job,
            stage,
            dispatch,
            claim,
            now_ms: self.clock.now_ms(),
            usage_revision: 0,
            recovery: None,
        };
        Ok(ClaimedStage::Ready(Box::new((
            ClaimedAttempt {
                context,
                intent,
                config,
                resolved_config,
                is_local,
                route,
                mode,
                resume,
                credentials,
                quota,
            },
            inputs,
        ))))
    }

    async fn execute_claimed_attempt(
        &self,
        attempt: ClaimedAttempt,
        inputs: dispatch::ResolvedInputs,
        retry: &mut RetryState,
    ) -> Result<Option<PublishedImage>, RuntimeError> {
        let dispatch = attempt.context.dispatch;
        self.usage
            .record_sources(
                &ExecutionScope {
                    owner: attempt.context.job.owner.clone(),
                    job: attempt.context.job.job,
                    stage: attempt.context.stage.stage,
                    dispatch,
                },
                &inputs.receipts,
            )
            .await?;
        let call_id = crate::cost::pinned_call_id(dispatch.as_bytes());
        if !attempt.is_local {
            self.costs
                .start_pinned(
                    &call_id,
                    attempt.route.as_ref().ok_or(RuntimeError::InvalidRecord)?,
                )
                .await
                .map_err(RuntimeError::Cost)?;
        }
        if !attempt.resume {
            if self
                .admission
                .mark_sent(
                    &DispatchAdmission {
                        job: &attempt.context.job,
                        stage: &attempt.context.stage,
                        dispatch,
                        claim: attempt.context.claim,
                        config: &attempt.config,
                        quote: attempt.route.as_ref(),
                        sources: &inputs.receipts,
                    },
                    attempt.mode,
                )
                .await?
                == SendAuthorization::AlreadySent
            {
                if let Some(route) = &attempt.route {
                    let usage = self
                        .retain_usage(
                            &attempt.context,
                            route,
                            UsageEvidence::Unknown,
                            &[],
                            None,
                            false,
                        )
                        .await?;
                    self.project_usage(&usage).await?;
                }
                self.complete(&attempt.context, CompletionOutcome::Unknown)
                    .await?;
                self.admission
                    .outcome(&attempt.context.job, dispatch, attempt.mode, None)
                    .await?;
                return Err(RuntimeError::ProviderUnknown);
            }
            self.execution
                .mark_sent(
                    &MarkSentCommand::new(
                        attempt.context.job.owner.clone(),
                        attempt.context.job.job,
                        attempt.context.stage.stage,
                        dispatch,
                        attempt.context.claim,
                        attempt.context.stage.claim_generation,
                        self.clock.now_ms(),
                    )
                    .map_err(|_| RuntimeError::InvalidRecord)?,
                )
                .await
                .map_err(RuntimeError::Execution)?;
            self.emit(
                crate::telemetry::EventKind::Sent,
                &attempt.context.job,
                &attempt.context.stage,
                Some(dispatch),
            );
        }
        let timeout = super::super::lease::provider_call_timeout(
            &attempt.config,
            attempt.context.stage.lease_until_ms,
            self.clock.now_ms(),
        )?;
        let execution_started = Instant::now();
        if attempt.is_local {
            self.emit(
                crate::telemetry::EventKind::TransformStarted,
                &attempt.context.job,
                &attempt.context.stage,
                Some(dispatch),
            );
        }
        let executed = dispatch::execute(
            dispatch::DispatchInput {
                context: &attempt.context,
                intent: &attempt.intent,
                config: &attempt.resolved_config,
                codex_home: self.settings.codex_home.as_deref(),
                timeout,
                resume: attempt.resume,
                telemetry: &self.telemetry,
                event_context: self.event_context(
                    &attempt.context.job,
                    &attempt.context.stage,
                    Some(dispatch),
                ),
            },
            &self.execution,
            inputs,
            &attempt.credentials,
        )
        .await;
        match executed {
            Ok(image) => {
                self.finish_executed_image(attempt, timeout, execution_started, image)
                    .await
            }
            Err(failure) => self.finish_failed_execution(attempt, failure, retry).await,
        }
    }

    async fn finish_executed_image(
        &self,
        attempt: ClaimedAttempt,
        timeout: Duration,
        execution_started: Instant,
        image: dispatch::ExecutedImage,
    ) -> Result<Option<PublishedImage>, RuntimeError> {
        let ClaimedAttempt {
            mut context,
            intent,
            resolved_config,
            is_local,
            route,
            mode,
            quota,
            ..
        } = attempt;
        let dispatch = context.dispatch;
        super::super::quota_gate::observe(
            quota,
            super::super::quota::QuotaAnswer::Succeeded,
            &self.telemetry,
            self.event_context(&context.job, &context.stage, Some(dispatch)),
        );
        let mut event = crate::telemetry::ImageEvent::new(
            if is_local {
                crate::telemetry::EventKind::TransformCompleted
            } else {
                crate::telemetry::EventKind::SupplierCompleted
            },
            self.event_context(&context.job, &context.stage, Some(dispatch)),
        )
        .elapsed(execution_started.elapsed());
        event.measurements.output_bytes = u64::try_from(image.bytes.len()).ok();
        self.telemetry.observe(event);
        let raw = if is_local {
            None
        } else {
            Some(
                self.retain_usage(
                    &context,
                    route.as_ref().ok_or(RuntimeError::InvalidRecord)?,
                    image.evidence,
                    &image.units,
                    Some(&image.bytes),
                    true,
                )
                .await?,
            )
        };
        context.usage_revision = raw.as_ref().map_or(Ok(0), |usage| {
            u32::try_from(usage.revision.0).map_err(|_| RuntimeError::InvalidRecord)
        })?;
        if !is_local && super::super::requires_final_selection(&context.job)? {
            self.finish_candidate(
                &context,
                &intent,
                &resolved_config,
                raw.as_ref().ok_or(RuntimeError::InvalidRecord)?,
                mode,
            )
            .await?;
            return Ok(None);
        }
        if !is_local {
            self.emit(
                crate::telemetry::EventKind::NormalizationStarted,
                &context.job,
                &context.stage,
                Some(dispatch),
            );
        }
        let normalization_started = Instant::now();
        let image = if is_local {
            image
        } else {
            dispatch::normalize_output(&context, &intent, &resolved_config, image, timeout).await?
        };
        if !is_local {
            self.telemetry.observe(
                crate::telemetry::ImageEvent::new(
                    crate::telemetry::EventKind::NormalizationCompleted,
                    self.event_context(&context.job, &context.stage, Some(dispatch)),
                )
                .elapsed(normalization_started.elapsed()),
            );
        }
        let checkpoint = self
            .publisher
            .store_output(
                &context,
                &PreparedImageOutput {
                    master: image.bytes,
                    display: None,
                },
            )
            .await?;
        self.emit(
            crate::telemetry::EventKind::OutputStored,
            &context.job,
            &context.stage,
            Some(dispatch),
        );
        self.complete(
            &context,
            CompletionOutcome::Succeeded {
                usage_revision: checkpoint.usage_revision,
                checkpoint,
            },
        )
        .await?;
        if let Some(raw) = raw {
            self.project_usage(&raw).await?;
        }
        let result = self.publish_output(&context).await?;
        self.publication_ack(&context, &result).await;
        self.admission
            .outcome(
                &context.job,
                dispatch,
                mode,
                Some(!result.private_reconciliation),
            )
            .await?;
        self.completed(&context, &result).await;
        Ok(Some(result))
    }

    async fn finish_failed_execution(
        &self,
        attempt: ClaimedAttempt,
        failure: dispatch::DispatchFailure,
        retry: &mut RetryState,
    ) -> Result<Option<PublishedImage>, RuntimeError> {
        let ClaimedAttempt {
            context,
            is_local,
            route,
            mode,
            credentials,
            quota,
            ..
        } = attempt;
        let dispatch = context.dispatch;
        let error = failure.error;
        let known_refusal = matches!(
            error,
            RuntimeError::ProviderRefused
                | RuntimeError::UnsupportedCapability
                | RuntimeError::SupplierFailure(
                    FailureCause::Refused
                        | FailureCause::InvalidOutput
                        | FailureCause::Provider
                        | FailureCause::QuotaExhausted
                )
        );
        let raw = if is_local {
            None
        } else {
            let observed = failure
                .usage
                .or_else(|| failure.api.as_deref().map(dispatch::retain_api_failure));
            Some(
                self.retain_usage(
                    &context,
                    route.as_ref().ok_or(RuntimeError::InvalidRecord)?,
                    observed
                        .as_ref()
                        .map_or(UsageEvidence::Unknown, |usage| usage.evidence),
                    observed
                        .as_ref()
                        .map_or(&[], |usage| usage.units.as_slice()),
                    observed.as_ref().map(|usage| usage.raw.as_slice()),
                    false,
                )
                .await?,
            )
        };
        if let (Some(failure), Some(raw)) = (&failure.api, &raw)
            && failure.retryable_submit_decline(raw.at_ms).is_some()
            && raw.evidence == UsageEvidence::Unknown
        {
            let receipt = self.retain_decline(&context, failure, raw, mode).await?;
            let queued = self
                .execution
                .requeue_declined(&DeclineRetryCommand {
                    claim: StageClaim {
                        scope: StageScope {
                            owner: receipt.scope.owner.clone(),
                            job: receipt.scope.job,
                            stage: receipt.scope.stage,
                        },
                        token: context.claim,
                        generation: context.stage.claim_generation,
                    },
                    dispatch,
                    now_ms: self.clock.now_ms(),
                })
                .await;
            match queued {
                Ok(stage) => {
                    retry.quota = quota;
                    retry.credentials = Some(credentials);
                    retry.next = Some((context.job.clone(), stage, receipt.retry_not_before_ms));
                    return Ok(None);
                }
                Err(
                    ExecutionError::Expired
                    | ExecutionError::Retired
                    | ExecutionError::DemandLapsed
                    | ExecutionError::Disabled
                    | ExecutionError::ConfigFenced { .. }
                    | ExecutionError::CapacityFull
                    | ExecutionError::OutputSealed,
                ) => {}
                Err(error) => return Err(RuntimeError::Execution(error)),
            }
            self.close_final_decline(&context, &receipt).await?;
            super::super::quota_gate::observe(
                quota,
                super::super::quota::QuotaAnswer::Inconclusive,
                &self.telemetry,
                self.event_context(&context.job, &context.stage, Some(dispatch)),
            );
            self.emit(
                crate::telemetry::EventKind::Unknown,
                &context.job,
                &context.stage,
                Some(dispatch),
            );
            return Err(RuntimeError::SupplierRateLimited);
        }
        super::super::quota_gate::observe(
            quota,
            if error == RuntimeError::SupplierQuotaExhausted {
                super::super::quota::QuotaAnswer::Exhausted
            } else {
                super::super::quota::QuotaAnswer::Inconclusive
            },
            &self.telemetry,
            self.event_context(&context.job, &context.stage, Some(dispatch)),
        );
        let definitive = known_refusal
            && (is_local
                || raw
                    .as_ref()
                    .is_some_and(|usage| usage.evidence != UsageEvidence::Unknown));
        let cause = error.failure_cause().unwrap_or(FailureCause::Refused);
        let outcome = if definitive {
            if let Some(usage) = &raw {
                CompletionOutcome::Unusable {
                    cause,
                    usage_revision: u32::try_from(usage.revision.0)
                        .map_err(|_| RuntimeError::InvalidRecord)?,
                }
            } else {
                CompletionOutcome::Failed { cause }
            }
        } else {
            error
                .failure_cause()
                .map_or(CompletionOutcome::Unknown, |cause| {
                    CompletionOutcome::UnknownWithCause { cause }
                })
        };
        self.complete(&context, outcome).await?;
        if definitive && let Some(usage) = &raw {
            self.finish_no_output(&context, usage, mode).await?;
            return Err(error);
        }
        if let Some(raw) = &raw {
            self.project_usage(raw).await?;
        }
        self.admission
            .outcome(
                &context.job,
                dispatch,
                mode,
                if definitive { Some(false) } else { None },
            )
            .await?;
        self.emit(
            if definitive {
                crate::telemetry::EventKind::Failed
            } else {
                crate::telemetry::EventKind::Unknown
            },
            &context.job,
            &context.stage,
            Some(dispatch),
        );
        Err(error)
    }
}
