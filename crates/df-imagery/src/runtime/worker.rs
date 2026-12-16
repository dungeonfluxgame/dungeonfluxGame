//! One owned native queue consumer. Stopping waits for the current owned execution.

mod attempt;
mod finalize;
mod poll;

use std::time::Duration;

use tokio::sync::oneshot;

use super::{dispatch, ports::*};
use crate::cost::{ImageCostProjection, UsageRevision};
use crate::execution::*;
use crate::publication::PublishedImage;
use crate::{ImageConfig, ImageJob, ImageJournal, ServiceClock};

/// Applied configuration and durable capacity scope acknowledged by this worker.
pub struct RuntimeSettings {
    pub config: ImageConfig,
    pub active_config_revision: u64,
    pub capacity: CapacityScope,
    pub poll_interval: Duration,
    /// The Codex home the Codex CLI child uses, where its image tool saves pictures; filled by
    /// the host. `None` looks for a Codex picture only in the attempt's outputs folder.
    pub codex_home: Option<std::path::PathBuf>,
}

/// Infrastructure-only composition; consumer requests continue through ImageService.
pub struct NativeImageRuntime<J, E, S, P, F, C, I, K, B, T, Q, U> {
    pub journal: J,
    pub execution: E,
    pub sources: S,
    pub publisher: P,
    pub admission: F,
    pub clock: C,
    pub ids: I,
    pub credentials: K,
    pub costs: B,
    pub cost_policy: Q,
    pub usage: U,
    pub telemetry: T,
    pub settings: RuntimeSettings,
}

#[derive(Default)]
pub(super) struct RuntimeCursors {
    queue: Option<QueueCursor>,
    pending_projection: Option<(DispatchId, UsageRevision)>,
    pub(super) prepared: Option<DispatchId>,
    pub(super) terminal: Option<TerminalCursor>,
}

/// Stop control for a runtime future kept by the host task owner. Shutdown awaits owned cleanup.
pub struct RuntimeHandle {
    stop: Option<oneshot::Sender<()>>,
    finished: oneshot::Receiver<()>,
}
impl RuntimeHandle {
    pub async fn shutdown(mut self) -> Result<(), RuntimeError> {
        if let Some(stop) = self.stop.take() {
            // A closed receiver means the worker already ended; completion still reports below.
            let _closed = stop.send(());
        }
        self.finished.await.map_err(|_| RuntimeError::WorkerFailed)
    }
}

/// Whether the worker loop keeps running after a stage ended with `error`.
///
/// These outcomes already completed their durable attempt and emitted telemetry, or belong to
/// another worker that holds or has finished the stage. Everything else means the runtime itself
/// is unsound and the loop must stop, so this list is deliberately short and pinned by tests.
fn stage_outcome_is_survivable(error: &RuntimeError) -> bool {
    matches!(
        error,
        RuntimeError::ProviderRefused
            | RuntimeError::ProviderUnknown
            | RuntimeError::SupplierQuotaExhausted
            | RuntimeError::SupplierRateLimited
            | RuntimeError::SupplierFailure(_)
            | RuntimeError::CostProjectionPending
            | RuntimeError::Execution(ExecutionError::LostClaim | ExecutionError::Superseded)
    )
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
    /// Returns owned work, never a detached task. The host retains the future in its task owner.
    pub fn start(
        self,
    ) -> (
        RuntimeHandle,
        impl std::future::Future<Output = Result<(), RuntimeError>>,
    ) {
        let (stop, mut stopped) = oneshot::channel();
        let (finished, completion) = oneshot::channel();
        let handle = RuntimeHandle {
            stop: Some(stop),
            finished: completion,
        };
        let future = async move {
            let result = async {
                self.validate()?;
                let mut cursors = RuntimeCursors::default();
                loop {
                    tokio::select! {
                        _ = &mut stopped => return Ok(()),
                        _ = tokio::time::sleep(self.settings.poll_interval) => {}
                    }
                    match Box::pin(
                        self.run_next_cursor(&mut cursors, Some(self.settings.poll_interval)),
                    )
                    .await
                    {
                        Ok(_) => {}
                        Err(error) if stage_outcome_is_survivable(&error) => {}
                        Err(error) => return Err(error),
                    }
                }
            }
            .await;
            // The host also retains the result future; this signal only acknowledges cleanup.
            let _closed = finished.send(());
            result
        };
        (handle, future)
    }

    pub(super) fn event_context(
        &self,
        job: &ImageJob,
        stage: &StageView,
        dispatch: Option<DispatchId>,
    ) -> crate::telemetry::EventContext {
        let mut context = crate::telemetry::EventContext::for_stage(job, stage, dispatch);
        context.gate_revision = Some(self.settings.active_config_revision);
        if crate::service::analysis_codec::is_analysis_intent(job.intent.bytes()) {
            if let Ok(intent) = crate::service::analysis_codec::decode_analysis(job.intent.bytes())
            {
                context.purpose = Some(intent.purpose.purpose);
                context.analysis_kind = Some(match intent.operation {
                    crate::ImageAnalysisOperation::PhotoInspection(_) => {
                        crate::telemetry::AnalysisKind::PhotoInspection
                    }
                    crate::ImageAnalysisOperation::HeadLocations(_) => {
                        crate::telemetry::AnalysisKind::HeadLocations
                    }
                    crate::ImageAnalysisOperation::Segmentation(_) => {
                        crate::telemetry::AnalysisKind::Segmentation
                    }
                    crate::ImageAnalysisOperation::StagingIdentity(_) => {
                        crate::telemetry::AnalysisKind::StagingIdentity
                    }
                    crate::ImageAnalysisOperation::StagingFacing(_) => {
                        crate::telemetry::AnalysisKind::StagingFacing
                    }
                });
            }
            return context;
        }
        if let Ok(intent) = super::retained_intent(job) {
            context.purpose = Some(intent.purpose.purpose);
            context.analysis_kind = match stage.kind {
                StageKind::Classification => {
                    Some(crate::telemetry::AnalysisKind::CreatorClassification)
                }
                StageKind::Inspection => Some(crate::telemetry::AnalysisKind::Inspection),
                _ => None,
            };
            if !matches!(
                stage.kind,
                StageKind::LocalTransform | StageKind::Classification | StageKind::Inspection
            ) && let Ok(config) = super::retained_config(job)
            {
                context.backend = Some(dispatch::backend(&config, &intent));
            }
        }
        context
    }

    pub(super) fn emit(
        &self,
        kind: crate::telemetry::EventKind,
        job: &ImageJob,
        stage: &StageView,
        dispatch: Option<DispatchId>,
    ) {
        self.telemetry.observe(crate::telemetry::ImageEvent::new(
            kind,
            self.event_context(job, stage, dispatch),
        ));
    }

    pub(super) async fn publication_ack(
        &self,
        context: &PublicationContext,
        result: &PublishedImage,
    ) {
        let mut event_context = self.terminal_event_context(context).await;
        event_context.asset = Some(result.asset);
        self.telemetry.observe(crate::telemetry::ImageEvent::new(
            crate::telemetry::EventKind::Published,
            event_context,
        ));
    }
    pub(super) async fn completed(&self, context: &PublicationContext, result: &PublishedImage) {
        let mut event_context = self.terminal_event_context(context).await;
        event_context.asset = Some(result.asset);
        self.telemetry.observe(crate::telemetry::ImageEvent::new(
            crate::telemetry::EventKind::Completed,
            event_context,
        ));
    }
    async fn terminal_event_context(
        &self,
        context: &PublicationContext,
    ) -> crate::telemetry::EventContext {
        let mut event = self.event_context(&context.job, &context.stage, Some(context.dispatch));
        match self
            .execution
            .read_stage_basis(&context.job.owner, &context.job.job, &context.stage.stage)
            .await
        {
            Ok(basis) => {
                event.config_revision = Some(basis.config_revision);
                event.parent_attempt = basis.parent_dispatch;
            }
            Err(_) => self.telemetry.observe(
                crate::telemetry::ImageEvent::new(
                    crate::telemetry::EventKind::Failed,
                    event.clone(),
                )
                .failed(crate::telemetry::FailureKind::Journal),
            ),
        }
        event
    }

    fn validate(&self) -> Result<(), RuntimeError> {
        self.settings
            .config
            .validate()
            .map_err(|_| RuntimeError::InvalidConfiguration)?;
        if self.settings.active_config_revision == 0 || self.settings.poll_interval.is_zero() {
            return Err(RuntimeError::InvalidConfiguration);
        }
        Ok(())
    }
}

#[cfg(test)]
mod survivable_outcome_tests {
    use super::*;

    #[test]
    fn a_stage_another_worker_holds_or_finished_does_not_stop_the_loop() {
        for error in [
            RuntimeError::Execution(ExecutionError::LostClaim),
            RuntimeError::Execution(ExecutionError::Superseded),
            RuntimeError::ProviderRefused,
            RuntimeError::ProviderUnknown,
            RuntimeError::SupplierRateLimited,
            RuntimeError::CostProjectionPending,
        ] {
            assert!(stage_outcome_is_survivable(&error), "{error:?}");
        }
    }

    #[test]
    fn a_fault_in_the_runtime_itself_stops_the_loop() {
        for error in [
            RuntimeError::InvalidRecord,
            RuntimeError::InvalidConfiguration,
            RuntimeError::StorageUnavailable,
            RuntimeError::WorkerFailed,
            RuntimeError::TelemetryUnavailable,
            RuntimeError::Execution(ExecutionError::InvalidRecord),
        ] {
            assert!(!stage_outcome_is_survivable(&error), "{error:?}");
        }
    }
}
