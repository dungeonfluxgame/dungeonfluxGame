//! Queue polling, unsent deferral, and dispatch admission helpers for the native worker.

use std::time::Duration;

use super::super::{dispatch, ports::*};
use super::{NativeImageRuntime, RuntimeCursors};
use crate::cost::ImageCostProjection;
use crate::execution::*;
use crate::intent_codec::DecodedIntent;
use crate::publication::PublishedImage;
use crate::{ImageJob, ImageJournal, PolicyDecision, PolicyInput, ServiceClock, decide};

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
    /// Executes at most one durably queued stage, preserving the same dispatch on recovery.
    pub async fn run_next(&self) -> Result<Option<PublishedImage>, RuntimeError> {
        Box::pin(self.run_next_cursor(&mut RuntimeCursors::default(), None)).await
    }
    pub(super) async fn run_next_cursor(
        &self,
        cursors: &mut RuntimeCursors,
        budget: Option<Duration>,
    ) -> Result<Option<PublishedImage>, RuntimeError> {
        self.validate()?;
        for usage in self
            .usage
            .pending_usage(self.settings.capacity.as_str(), 1)
            .await?
        {
            let key = (usage.dispatch, usage.revision);
            let observed = cursors.pending_projection != Some(key);
            match self.project_usage_observed(&usage, observed).await {
                Ok(()) => cursors.pending_projection = None,
                Err(RuntimeError::CostProjectionPending) => {
                    cursors.pending_projection = Some(key);
                    return Err(RuntimeError::CostProjectionPending);
                }
                Err(error) => {
                    cursors.pending_projection = None;
                    return Err(error);
                }
            }
        }
        if let Some(result) = Box::pin(self.recover_next()).await? {
            return Ok(Some(result));
        }
        Box::pin(self.cleanup_unsent(cursors)).await?;
        let cursor = &mut cursors.queue;
        let queue_started = std::time::Instant::now();
        let mut attempted = false;
        loop {
            if attempted && budget.is_some_and(|budget| queue_started.elapsed() >= budget) {
                return Ok(None);
            }
            let page = self
                .execution
                .scan_queue_after(
                    self.settings.capacity.as_str(),
                    *cursor,
                    1,
                    self.clock.now_ms(),
                )
                .await
                .map_err(RuntimeError::Execution)?;
            *cursor = page.next;
            attempted = true;
            let Some(queued) = page.stages.first() else {
                return Ok(None);
            };
            let job = self
                .journal
                .read_job(&queued.owner, queued.job)
                .await
                .map_err(RuntimeError::Journal)?
                .ok_or(RuntimeError::InvalidRecord)?;
            let stage = self
                .execution
                .read_stage(&queued.owner, &queued.job, &queued.stage)
                .await
                .map_err(RuntimeError::Execution)?;
            match Box::pin(self.run_queued(job.clone(), stage.clone())).await {
                Err(
                    error @ (RuntimeError::CredentialUnavailable
                    | RuntimeError::UnsupportedCapability),
                ) => {
                    let reason = if error == RuntimeError::CredentialUnavailable {
                        super::super::PreflightCause::MissingCredential
                    } else {
                        super::super::PreflightCause::UnsupportedProfile
                    };
                    match Box::pin(self.finish_preflight_rejection(&job, &stage, reason)).await {
                        Ok(()) => {}
                        Err(RuntimeError::Execution(
                            ExecutionError::Retired
                            | ExecutionError::Expired
                            | ExecutionError::DemandLapsed
                            | ExecutionError::LostClaim,
                        )) => {}
                        Err(error) => return Err(error),
                    }
                    if cursor.is_none() {
                        return Ok(None);
                    }
                }
                Err(
                    error @ (RuntimeError::Expired
                    | RuntimeError::Cancelled
                    | RuntimeError::Execution(
                        ExecutionError::Retired
                        | ExecutionError::Expired
                        | ExecutionError::DemandLapsed,
                    )),
                ) => {
                    let expired = matches!(
                        error,
                        RuntimeError::Expired | RuntimeError::Execution(ExecutionError::Expired)
                    );
                    let mut event = crate::telemetry::ImageEvent::new(
                        if expired {
                            crate::telemetry::EventKind::Failed
                        } else {
                            crate::telemetry::EventKind::Cancelled
                        },
                        self.event_context(&job, &stage, None),
                    );
                    event.failure = Some(if expired {
                        crate::telemetry::FailureKind::Expired
                    } else {
                        crate::telemetry::FailureKind::Cancelled
                    });
                    self.telemetry.observe(event);
                    if cursor.is_none() {
                        return Ok(None);
                    }
                }
                Err(
                    error @ (RuntimeError::SourceDenied
                    | RuntimeError::QuotaBlocked { .. }
                    | RuntimeError::Disabled
                    | RuntimeError::Execution(
                        ExecutionError::Disabled | ExecutionError::ConfigFenced { .. },
                    )),
                ) => {
                    if error == RuntimeError::SourceDenied {
                        match Box::pin(self.close_queued_denied_sources(&job, &stage)).await {
                            Ok(true) => {
                                if cursor.is_none() {
                                    return Ok(None);
                                }
                                continue;
                            }
                            Ok(false)
                            | Err(RuntimeError::Execution(
                                ExecutionError::LostClaim
                                | ExecutionError::CapacityFull
                                | ExecutionError::Retired
                                | ExecutionError::Expired
                                | ExecutionError::DemandLapsed
                                | ExecutionError::Disabled
                                | ExecutionError::ConfigFenced { .. },
                            )) => {}
                            Err(error) => return Err(error),
                        }
                    }
                    self.defer_unsent(&job, &stage, &error).await?;
                    if cursor.is_none() {
                        return Ok(None);
                    }
                }
                Err(error) => {
                    super::super::diagnostics::correlate_failure(
                        &self.telemetry,
                        &error,
                        self.event_context(&job, &stage, None),
                    );
                    return Err(error);
                }
                result => return result,
            }
        }
    }

    async fn defer_unsent(
        &self,
        job: &ImageJob,
        stage: &StageView,
        reason: &RuntimeError,
    ) -> Result<(), RuntimeError> {
        let now = self.clock.now_ms();
        let current = self
            .execution
            .read_current_dispatch(&job.owner, &job.job, &stage.stage)
            .await
            .map_err(RuntimeError::Execution)?;
        let stage = self
            .execution
            .read_stage(&job.owner, &job.job, &stage.stage)
            .await
            .map_err(RuntimeError::Execution)?;
        if stage.state == StageState::Released {
            return Ok(());
        }
        let context = self.event_context(
            job,
            &stage,
            current.as_ref().map(|dispatch| dispatch.dispatch),
        );
        self.telemetry.observe(
            crate::telemetry::ImageEvent::new(crate::telemetry::EventKind::Failed, context).failed(
                if matches!(
                    reason,
                    RuntimeError::Disabled
                        | RuntimeError::Execution(
                            ExecutionError::Disabled | ExecutionError::ConfigFenced { .. }
                        )
                ) {
                    crate::telemetry::FailureKind::Disabled
                } else if matches!(reason, RuntimeError::QuotaBlocked { .. }) {
                    crate::telemetry::FailureKind::Capacity
                } else {
                    crate::telemetry::FailureKind::Authorization
                },
            ),
        );
        if current.is_some() || stage.lease_until_ms > now {
            return Ok(());
        }
        let backoff = self
            .settings
            .config
            .retry
            .backoff_secs
            .checked_mul(1000)
            .ok_or(RuntimeError::InvalidConfiguration)?
            .max(
                u64::try_from(self.settings.poll_interval.as_millis())
                    .map_err(|_| RuntimeError::InvalidConfiguration)?,
            );
        let due = now
            .checked_add(i64::try_from(backoff).map_err(|_| RuntimeError::InvalidConfiguration)?)
            .ok_or(RuntimeError::InvalidConfiguration)?;
        let due = match reason {
            RuntimeError::QuotaBlocked {
                retry_at_ms: Some(quota_due),
                ..
            } => due.max(*quota_due),
            _ => due,
        };
        match self
            .execution
            .defer_queued(
                &DeferQueuedCommand::new(
                    StageScope {
                        owner: job.owner.clone(),
                        job: job.job,
                        stage: stage.stage,
                    },
                    due,
                    match reason {
                        RuntimeError::QuotaBlocked { notice, .. } => *notice,
                        _ => None,
                    },
                    now,
                )
                .map_err(|_| RuntimeError::InvalidRecord)?,
            )
            .await
        {
            Ok(()) => {}
            Err(
                ExecutionError::Retired
                | ExecutionError::Expired
                | ExecutionError::DemandLapsed
                | ExecutionError::LostClaim
                | ExecutionError::OutputSealed,
            ) => return Ok(()),
            Err(error) => return Err(RuntimeError::Execution(error)),
        }
        let mut event = crate::telemetry::ImageEvent::new(
            crate::telemetry::EventKind::SourceDeferred,
            self.event_context(job, &stage, None),
        );
        event.measurements.quota_deferral = match reason {
            RuntimeError::QuotaBlocked { notice, .. } => *notice,
            _ => None,
        };
        event.measurements.retry_after_ms =
            Some(u64::try_from(due - now).map_err(|_| RuntimeError::InvalidConfiguration)?);
        event.failure = Some(if matches!(reason, RuntimeError::QuotaBlocked { .. }) {
            crate::telemetry::FailureKind::Capacity
        } else if matches!(reason, RuntimeError::SourceDenied) {
            crate::telemetry::FailureKind::Authorization
        } else {
            crate::telemetry::FailureKind::Disabled
        });
        self.telemetry.observe(event);
        Ok(())
    }

    /// Refuses with `Disabled` when the applied policy no longer admits `policy`.
    pub(super) fn require_policy_admission(
        &self,
        policy: &PolicyInput,
    ) -> Result<(), RuntimeError> {
        if matches!(decide(&self.settings.config, policy), PolicyDecision::Admit) {
            Ok(())
        } else {
            Err(RuntimeError::Disabled)
        }
    }

    /// The policy gate of an analytic stage (classification, inspection or extraction): a
    /// provider call that publishes nothing by itself.
    pub(super) fn require_analytic_admission(
        &self,
        intent: &DecodedIntent,
    ) -> Result<(), RuntimeError> {
        self.require_policy_admission(&PolicyInput::new(
            intent.purpose.purpose,
            dispatch::backend(&self.settings.config, intent),
            intent.execution,
            true,
            false,
            false,
        ))
    }

    /// Admits and prepares a fresh dispatch for a claimed stage. `None` when a campaign artwork
    /// election is still pending or was resolved by another stage, so this stage sends nothing.
    /// A declined retry whose admission is refused releases its claim before the refusal returns.
    pub(super) async fn admit_fresh_dispatch(
        &self,
        admission: &DispatchAdmission<'_>,
        retrying: bool,
    ) -> Result<Option<DispatchMode>, RuntimeError> {
        let (job, stage, claim) = (admission.job, admission.stage, admission.claim);
        let admitted = if matches!(stage.kind, StageKind::Generation | StageKind::Edit)
            && crate::service::artifact_recipe::retained_campaign_artifact_recipe(
                &job.intent,
                &job.config,
            )
            .map_err(RuntimeError::Journal)?
            .is_some()
        {
            match self.admission.admit_with_artifact(admission).await {
                Ok(ArtifactAdmission::Admitted(mode)) => Ok(mode),
                Ok(ArtifactAdmission::ArtifactPending | ArtifactAdmission::ArtifactResolved) => {
                    return Ok(None);
                }
                Err(error) => Err(error),
            }
        } else {
            self.admission.admit(admission).await
        };
        let mode = match admitted {
            Ok(mode) => mode,
            Err(error) => {
                if retrying
                    && matches!(
                        error,
                        RuntimeError::ProviderRefused
                            | RuntimeError::SourceDenied
                            | RuntimeError::Disabled
                            | RuntimeError::UnsupportedCapability
                            | RuntimeError::CredentialUnavailable
                    )
                {
                    self.execution
                        .release(
                            &ReleaseCommand::new(
                                job.owner.clone(),
                                job.job,
                                stage.stage,
                                claim,
                                stage.claim_generation,
                                self.clock.now_ms(),
                            )
                            .map_err(|_| RuntimeError::InvalidRecord)?,
                        )
                        .await
                        .map_err(RuntimeError::Execution)?;
                }
                return Err(error);
            }
        };
        if stage.local_accounting != mode.is_local() {
            return Err(RuntimeError::InvalidRecord);
        }
        self.execution
            .prepare(
                &PrepareCommand::new(
                    StageClaim {
                        scope: StageScope {
                            owner: job.owner.clone(),
                            job: job.job,
                            stage: stage.stage,
                        },
                        token: claim,
                        generation: stage.claim_generation,
                    },
                    admission.dispatch,
                    mode,
                    self.clock.now_ms(),
                )
                .map_err(|_| RuntimeError::InvalidRecord)?,
            )
            .await
            .map_err(RuntimeError::Execution)?;
        self.emit(
            crate::telemetry::EventKind::Admitted,
            job,
            stage,
            Some(admission.dispatch),
        );
        Ok(Some(mode))
    }
}
