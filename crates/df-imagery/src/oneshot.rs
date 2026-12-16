//! One picture from one prompt through the Codex CLI image backend, with no journal, no database
//! and no durable job.
//!
//! The durable service is the way the game asks for pictures it will keep; this is the direct
//! door for a developer tool that wants a single image now. It builds the same backend request
//! the service builds (`codex app-server` over stdio, a verified artifact inside an owned output
//! directory), runs it to a verified file, reads the bytes and removes the attempt directories.
//! It never prices anything, never retries and never falls back to another provider: a timeout,
//! an interruption or a refusal comes back as a typed `OneShotError` and the caller decides.
//!
//! The Codex CLI picks its own picture size and cannot write transparency. The size asked for is
//! only a request; the real size is read from the delivered bytes.
//!
//! The child process inherits the ambient environment, so the signed-in Codex home is chosen by
//! `CODEX_HOME` in the environment of the process that calls this. The caller checks that before
//! calling and names the same home in `OneShotConfig::codex_home`, where the image tool saves its
//! pictures; nothing here reads the environment or a credential file.
//!
//! `generate` is `Send`, so a host awaits it on its own task; only the attempt folder and the
//! delivered file are touched on blocking threads.

use std::time::Instant;

use sha2::{Digest, Sha256};

use crate::backends::codex_cli::process::{ProcessRunner, TokioProcessRunner};
use crate::backends::codex_cli::{
    AlphaRequirement, CodexCliConfig, CodexError, CodexImageRequest, CodexOutcome, execute,
};
use crate::output::OutputFormat;
use crate::request::TextPrompt;

mod aspect;
mod staging;
mod types;

#[cfg(test)]
mod tests;

pub use types::{
    BACKEND_NAME, CleanupCause, CleanupError, MAXIMUM_MESSAGE_BYTES, MAXIMUM_PICTURES,
    MAXIMUM_PROMPT_CHARS, MAXIMUM_STDOUT_BYTES, OneShotConfig, OneShotError, OneShotImage,
    OneShotRequest,
};

use aspect::{normalize_edit_aspect, should_normalize_edit_aspect};
use staging::{AttemptFolder, describe, read_delivered, record_unreturned_cleanup, stage_pictures};
use types::{dimensions, map_failure, map_unknown};

/// Makes one picture. The deadline is absolute for the whole attempt.
pub async fn generate(
    config: &OneShotConfig,
    request: &OneShotRequest,
) -> Result<OneShotImage, OneShotError> {
    generate_with_runner(config, request, &TokioProcessRunner).await
}

async fn generate_with_runner<R>(
    config: &OneShotConfig,
    request: &OneShotRequest,
    runner: &R,
) -> Result<OneShotImage, OneShotError>
where
    R: ProcessRunner,
{
    if config.deadline.is_zero() {
        return Err(OneShotError::InvalidConfig("the deadline must not be zero"));
    }
    let mut backend = CodexCliConfig::new(config.executable.clone())
        .map_err(|_| OneShotError::InvalidConfig("the Codex executable path is not usable"))?;
    if let Some(model) = &config.agent_model {
        backend = backend
            .with_agent_model(model)
            .map_err(|_| OneShotError::InvalidConfig("the agent model is blank"))?;
    }
    if let Some(home) = &config.codex_home {
        backend = backend.with_codex_home(home.clone());
    }
    if !config.extra_args.is_empty() {
        backend = backend.with_extra_args(config.extra_args.clone());
    }
    if let Some(effort) = &config.reasoning_effort {
        backend = backend
            .with_reasoning_effort(effort)
            .map_err(|_| OneShotError::InvalidConfig("the reasoning effort is not usable"))?;
    }
    if request.prompt.chars().count() > MAXIMUM_PROMPT_CHARS {
        return Err(OneShotError::InvalidRequest("the prompt is too long"));
    }
    let backend = backend
        .with_max_prompt_chars(MAXIMUM_PROMPT_CHARS)
        .and_then(|backend| backend.with_max_message_bytes(MAXIMUM_MESSAGE_BYTES))
        .and_then(|backend| backend.with_max_stdout_bytes(MAXIMUM_STDOUT_BYTES))
        .map_err(|_| OneShotError::InvalidConfig("the backend limits are not usable"))?;
    let prompt = TextPrompt::new(&request.prompt, 1)
        .map_err(|_| OneShotError::InvalidRequest("the prompt is empty"))?;
    let dimensions = dimensions(request)?;
    if usize::from(request.base.is_some()) + request.references.len() > MAXIMUM_PICTURES {
        return Err(OneShotError::InvalidRequest(
            "the request attaches more pictures than the backend takes",
        ));
    }
    let (folder, attempt) = AttemptFolder::create(&config.work_root).await?;
    let base_dims = request
        .base
        .as_deref()
        .and_then(describe)
        .map(|(_, width, height)| (width, height));
    let (kind, references) = match stage_pictures(attempt.inputs(), request).await {
        Ok(staged) => staged,
        Err(error) => {
            record_unreturned_cleanup(folder.remove().await, &error);
            return Err(error);
        }
    };
    let backend_request = CodexImageRequest::new(
        prompt,
        kind,
        references,
        dimensions,
        AlphaRequirement::Either,
        OutputFormat::Png,
    );
    let started = Instant::now();
    let mut outcome = execute(
        &backend,
        &backend_request,
        &attempt,
        runner,
        config.deadline,
        None,
    )
    .await;
    // Allow exactly 1 safe automatic retry ONLY when the model answered in text without calling
    // `image_generation` (`CodexError::NoArtifact`, $0 image cost incurred). Never auto-retry
    // moderation, usage limits, timeouts, or any uncertain (`Unknown`) outcome.
    if matches!(
        outcome,
        CodexOutcome::Failed {
            error: CodexError::NoArtifact,
            ..
        }
    ) {
        let remaining = config.deadline.saturating_sub(started.elapsed());
        if !remaining.is_zero() {
            df_observe::record_audit_line(
                "IMAGERY",
                "IMAGERY codex_retry reason=no_artifact attempt=2".to_owned(),
            );
            outcome = execute(
                &backend,
                &backend_request,
                &attempt,
                runner,
                remaining,
                None,
            )
            .await;
        }
    }
    let elapsed = started.elapsed();
    let delivered = match outcome {
        CodexOutcome::Ready { receipt, usage } => read_delivered(
            receipt.path().to_owned(),
            receipt.digest_sha256_hex().to_owned(),
            receipt.byte_len() as u64,
        )
        .await
        .map(|bytes| (bytes, usage.input_tokens(), usage.output_tokens())),
        CodexOutcome::Failed { error, .. } => Err(map_failure(error)),
        CodexOutcome::Unknown { reason, .. } => Err(map_unknown(reason)),
    };
    let cleanup = folder.remove().await;
    let described = delivered.and_then(|delivered| {
        let described = describe(&delivered.0).ok_or(OneShotError::Refused {
            detail: "the delivered file is not a readable picture".to_owned(),
        })?;
        Ok((delivered, described))
    });
    let ((mut bytes, input_tokens, output_tokens), (mut mime, mut width_px, mut height_px)) =
        match described {
            Ok(described) => described,
            Err(error) => {
                record_unreturned_cleanup(cleanup, &error);
                return Err(error);
            }
        };
    if let Some(base_px) = base_dims {
        let asked_px = (request.width_px, request.height_px);
        let delivered_px = (width_px, height_px);
        if should_normalize_edit_aspect(asked_px, delivered_px) {
            let original = bytes;
            let normalized = tokio::task::spawn_blocking(move || {
                normalize_edit_aspect(&original, delivered_px, asked_px, base_px)
                    .map_err(|()| original)
            })
            .await;
            match normalized {
                Ok(Ok(fixed)) => {
                    df_observe::record_audit_line(
                        "IMAGERY",
                        format!(
                            "IMAGERY aspect_normalized from={}x{} to={}x{} asked={}x{}",
                            delivered_px.0,
                            delivered_px.1,
                            fixed.width_px,
                            fixed.height_px,
                            asked_px.0,
                            asked_px.1,
                        ),
                    );
                    bytes = fixed.bytes;
                    mime = fixed.mime;
                    width_px = fixed.width_px;
                    height_px = fixed.height_px;
                }
                Ok(Err(original)) => {
                    bytes = original;
                }
                Err(_) => {
                    record_unreturned_cleanup(cleanup, &OneShotError::Internal);
                    return Err(OneShotError::Internal);
                }
            }
        }
    }
    Ok(OneShotImage {
        sha256_hex: crate::lower_hex(&Sha256::digest(&bytes)),
        bytes,
        mime,
        width_px,
        height_px,
        elapsed,
        input_tokens,
        output_tokens,
        cleanup,
    })
}
