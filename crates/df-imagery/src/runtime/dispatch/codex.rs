//! Codex CLI supplier execution, attempt staging, usage accounting, and lifecycle telemetry.

use super::super::ports::RuntimeError;
use super::{DispatchFailure, DispatchInput, ExecutedImage, ObservedDispatchUsage, prompt, unit};
use crate::backends::codex_cli;
use crate::{ImageOperation, OutputFormat, SourceRef};

pub(super) async fn codex(
    input: DispatchInput<'_>,
    references: Vec<(SourceRef, Vec<u8>)>,
) -> Result<ExecutedImage, DispatchFailure> {
    let DispatchInput {
        context,
        intent,
        config,
        codex_home,
        timeout,
        resume: _,
        telemetry,
        event_context,
    } = input;
    let directory =
        std::path::PathBuf::from(config.codex.workdir.as_str()).join(context.dispatch.to_hex());
    let (dirs, references) =
        tokio::task::spawn_blocking(move || stage_codex_attempt(&directory, references))
            .await
            .map_err(|_| RuntimeError::WorkerFailed)?
            .map_err(|_| RuntimeError::StorageUnavailable)?;
    let mut staged = Vec::with_capacity(references.len());
    for (path, digest) in references {
        staged.push(
            codex_cli::StagedReference::new(path, &digest)
                .map_err(|_| RuntimeError::InvalidConfiguration)?,
        );
    }
    let mut cli =
        codex_cli::CodexCliConfig::new(std::path::PathBuf::from(config.codex.executable.as_str()))
            .map_err(|_| RuntimeError::InvalidConfiguration)?
            .with_request_limits(&config.request_limits)
            .map_err(|_| RuntimeError::InvalidConfiguration)?
            .with_max_artifact_bytes(config.transforms.max_output_bytes)
            .map_err(|_| RuntimeError::InvalidConfiguration)?
            .with_max_message_bytes(config.codex.max_message_bytes)
            .map_err(|_| RuntimeError::InvalidConfiguration)?
            .with_max_stdout_bytes(config.codex.max_stdout_bytes)
            .map_err(|_| RuntimeError::InvalidConfiguration)?
            .with_max_stderr_bytes(config.codex.max_stderr_bytes)
            .map_err(|_| RuntimeError::InvalidConfiguration)?;
    if let Some(agent) = &config.codex.agent_model {
        cli = cli
            .with_agent_model(agent.as_str())
            .map_err(|_| RuntimeError::InvalidConfiguration)?;
    }
    if let Some(home) = codex_home {
        cli = cli.with_codex_home(home.to_owned());
    }
    let request = codex_cli::CodexImageRequest::new(
        prompt(intent)?.clone(),
        if matches!(intent.operation, ImageOperation::Edit(_)) {
            codex_cli::ImageKind::Edit
        } else {
            codex_cli::ImageKind::Generate
        },
        staged,
        intent
            .output
            .generated()
            .ok_or(RuntimeError::InvalidRecord)?,
        // Codex cannot write transparency; the extraction stage after it cuts the figure out.
        codex_cli::AlphaRequirement::Either,
        // Codex writes PNG whatever format is asked for, so a JPEG or WebP delivery would fail
        // verification. `normalize_output` re-encodes the PNG to the delivered encoding.
        OutputFormat::Png,
    );
    telemetry.observe(crate::telemetry::ImageEvent::new(
        crate::telemetry::EventKind::CodexStarted,
        event_context.clone(),
    ));
    let started = std::time::Instant::now();
    let outcome = codex_cli::execute(
        &cli,
        &request,
        &dirs,
        &codex_cli::process::TokioProcessRunner,
        timeout,
        None,
    )
    .await;
    telemetry.observe(codex_outcome_event(&outcome, event_context).elapsed(started.elapsed()));
    match outcome {
        codex_cli::CodexOutcome::Ready { receipt, usage } => {
            let observed = codex_usage(usage);
            let path = receipt.path().to_owned();
            let expected_digest = receipt.digest_sha256_hex().to_owned();
            let max_bytes = receipt.byte_len() as u64;
            let unread = |error| DispatchFailure {
                error,
                usage: Some(codex_usage(usage)),
                api: None,
            };
            let bytes = tokio::task::spawn_blocking(move || {
                codex_cli::artifact::read_verified_bytes(&path, &expected_digest, max_bytes)
            })
            .await
            .map_err(|_| unread(RuntimeError::WorkerFailed))?
            .map_err(|error| match error {
                codex_cli::artifact::ArtifactError::DigestMismatch
                | codex_cli::artifact::ArtifactError::TooLarge { .. } => unread(
                    RuntimeError::SupplierFailure(crate::execution::FailureCause::InvalidOutput),
                ),
                _ => unread(RuntimeError::StorageUnavailable),
            })?;
            Ok(ExecutedImage {
                bytes,
                units: observed.units,
                evidence: observed.evidence,
            })
        }
        codex_cli::CodexOutcome::Failed { error, usage }
            if matches!(
                &error,
                codex_cli::CodexError::NoArtifact | codex_cli::CodexError::LostOutput
            ) =>
        {
            Err(DispatchFailure {
                error: RuntimeError::ProviderUnknown,
                usage: Some(codex_usage(usage)),
                api: None,
            })
        }
        codex_cli::CodexOutcome::Failed { error, usage } => Err(DispatchFailure {
            error: RuntimeError::SupplierFailure(match error {
                codex_cli::CodexError::Refused { .. } => crate::execution::FailureCause::Refused,
                codex_cli::CodexError::GenerationFailed {
                    kind: codex_cli::GenerationFailureKind::UsageLimited { .. },
                } => crate::execution::FailureCause::QuotaExhausted,
                codex_cli::CodexError::NoArtifact
                | codex_cli::CodexError::Artifact(_)
                | codex_cli::CodexError::Unsupported { .. } => {
                    crate::execution::FailureCause::InvalidOutput
                }
                codex_cli::CodexError::Transport { .. } | codex_cli::CodexError::LostOutput => {
                    crate::execution::FailureCause::TransportLost
                }
                _ => crate::execution::FailureCause::Provider,
            }),
            usage: Some(codex_usage(usage)),
            api: None,
        }),
        codex_cli::CodexOutcome::Unknown { reason, usage } => Err(DispatchFailure {
            error: RuntimeError::SupplierFailure(if reason == codex_cli::UnknownReason::Deadline {
                crate::execution::FailureCause::DeadlineExceeded
            } else {
                crate::execution::FailureCause::TransportLost
            }),
            usage: Some(codex_usage(usage)),
            api: None,
        }),
    }
}

/// Creates one Codex attempt's folders under `directory` and writes its reference pictures into
/// the inputs folder, on a blocking thread. Returns the folders and each staged reference's path
/// and lowercase hex digest, in order.
fn stage_codex_attempt(
    directory: &std::path::Path,
    references: Vec<(SourceRef, Vec<u8>)>,
) -> std::io::Result<(codex_cli::AttemptDirs, Vec<(std::path::PathBuf, String)>)> {
    let scratch = directory.join("scratch");
    let inputs = directory.join("inputs");
    let outputs = directory.join("outputs");
    for path in [&scratch, &inputs, &outputs] {
        std::fs::create_dir_all(path)?;
    }
    let mut staged = Vec::with_capacity(references.len());
    for (index, (pin, bytes)) in references.into_iter().enumerate() {
        let path = inputs.join(format!("reference-{index}.png"));
        std::fs::write(&path, bytes)?;
        staged.push((path, crate::lower_hex(pin.digest.as_bytes())));
    }
    Ok((
        codex_cli::AttemptDirs::new(scratch, inputs, outputs),
        staged,
    ))
}

fn codex_usage(usage: codex_cli::ObservedUsage) -> ObservedDispatchUsage {
    let mut units = vec![unit("calls", 1)];
    for (category, quantity) in [
        ("text_input", usage.input_tokens()),
        ("text_output", usage.output_tokens()),
        ("text_cached_input", usage.cached_input_tokens()),
        ("text_reasoning_output", usage.reasoning_output_tokens()),
    ] {
        if let Some(quantity) = quantity {
            units.push(unit(category, quantity));
        }
    }
    let cumulative = usage.cumulative_usage();
    let raw = serde_json::json!({
        "schema_revision": 1,
        "thread_cumulative": {
            "input_tokens": cumulative.input_tokens,
            "output_tokens": cumulative.output_tokens,
            "cached_input_tokens": cumulative.cached_input_tokens,
            "reasoning_output_tokens": cumulative.reasoning_output_tokens,
            "total_tokens": cumulative.total_tokens,
        },
        "input_tokens": usage.input_tokens(),
        "output_tokens": usage.output_tokens(),
        "cached_input_tokens": usage.cached_input_tokens(),
        "reasoning_output_tokens": usage.reasoning_output_tokens(),
        "total_tokens": usage.total_tokens(),
    })
    .to_string()
    .into_bytes();
    ObservedDispatchUsage {
        units,
        evidence: if usage.is_unknown() {
            crate::cost::UsageEvidence::Unknown
        } else {
            crate::cost::UsageEvidence::Reported
        },
        raw,
    }
}

/// Lifecycle event for one Codex turn. Carries only the outcome class and a failure kind; the
/// prompt, paths, stderr and supplier identifiers never reach telemetry.
fn codex_outcome_event(
    outcome: &codex_cli::CodexOutcome,
    context: crate::telemetry::EventContext,
) -> crate::telemetry::ImageEvent {
    use crate::telemetry::{EventKind, FailureKind, ImageEvent};
    match outcome {
        codex_cli::CodexOutcome::Ready { .. } => {
            ImageEvent::new(EventKind::CodexCompleted, context)
        }
        codex_cli::CodexOutcome::Failed { error, .. } => {
            let kind = match error {
                codex_cli::CodexError::Refused { .. }
                | codex_cli::CodexError::TurnFailed { .. }
                | codex_cli::CodexError::GenerationFailed {
                    kind: codex_cli::GenerationFailureKind::Reported { .. },
                } => FailureKind::ProviderRefused,
                codex_cli::CodexError::GenerationFailed {
                    kind: codex_cli::GenerationFailureKind::UsageLimited { .. },
                } => FailureKind::Capacity,
                codex_cli::CodexError::Artifact(_) | codex_cli::CodexError::Unsupported { .. } => {
                    FailureKind::Decode
                }
                codex_cli::CodexError::Configuration(_) | codex_cli::CodexError::Request(_) => {
                    FailureKind::Validation
                }
                codex_cli::CodexError::Transport { .. }
                | codex_cli::CodexError::Protocol(_)
                | codex_cli::CodexError::NoArtifact
                | codex_cli::CodexError::LostOutput
                | codex_cli::CodexError::Internal => FailureKind::ProviderUnknown,
            };
            ImageEvent::new(EventKind::Failed, context).failed(kind)
        }
        codex_cli::CodexOutcome::Unknown { .. } => {
            ImageEvent::new(EventKind::Unknown, context).failed(FailureKind::ProviderUnknown)
        }
    }
}
