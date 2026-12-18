//! Caller-driven FAL queue job handle: polling, cancellation, and encoded result acquisition.

use std::{fmt, future::Future, time::Duration};

use serde_json::Value;

use df_provider_api::{CheckedModalityRequest, RequestBasis, RequestError, RequestOwnerState};
use df_types::Usage;

use crate::media_container::{Mp4Audio, inspect_mp4, inspect_mp4_tracks, inspect_wave};
use crate::{
    FalQueueObservation, NativeHttpCause, ProviderRequestId, classify_fal_status_response,
};

use super::models::allows_audio_track;
use super::payload::{output_files, parse_json, queue_path, validate_output};
use super::provider::{NativeFalMediaProvider, QueueCall};
use super::types::{
    EncodedFalMedia, ExpectedMedia, FalCancellationObservation, FalMediaCause, FalMediaError,
    PreparedFalMediaResponse, error, http_facts,
};

/// One captured remote attempt. Polling/cancellation never submits another request.
pub struct FalMediaJob<'a, Semantic> {
    pub(super) provider: &'a NativeFalMediaProvider,
    pub(super) request: &'a CheckedModalityRequest<Semantic>,
    pub(super) id: ProviderRequestId,
    pub(super) status: String,
    pub(super) result: String,
    pub(super) cancel: String,
    pub(super) expected: ExpectedMedia,
    pub(super) completed: bool,
}

impl<Semantic> fmt::Debug for FalMediaJob<'_, Semantic> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FalMediaJob")
            .finish_non_exhaustive()
    }
}

impl<Semantic: Eq> FalMediaJob<'_, Semantic> {
    pub fn request_id(&self) -> &ProviderRequestId {
        &self.id
    }

    fn validate(
        &self,
        owner: &RequestOwnerState<'_, RequestBasis<Semantic>>,
    ) -> Result<Duration, FalMediaError> {
        self.request
            .validate_current(RequestOwnerState {
                current: owner.current,
                elapsed: owner.elapsed,
                cancelled: owner.cancelled,
            })
            .map_err(|r| error(FalMediaCause::Owner(r), Some(&self.id)))?;
        Ok(self
            .request
            .binding()
            .deadline
            .saturating_sub(owner.elapsed))
    }

    pub async fn status(
        &mut self,
        owner: RequestOwnerState<'_, RequestBasis<Semantic>>,
        cancellation: impl Future<Output = ()>,
    ) -> Result<FalQueueObservation, FalMediaError> {
        self.completed = false;
        let deadline = self.validate(&owner)?;
        let response = self
            .provider
            .execute(
                QueueCall::Status,
                queue_path(&self.status, self.provider.config.fixture_api)?,
                Vec::new(),
                deadline,
                cancellation,
                Some(&self.id),
            )
            .await?;
        let http = http_facts(&response, &self.provider.credential);
        let value =
            parse_json(&response, Some(&self.id)).map_err(|failure| failure.with_http(&http))?;
        if value
            .get("response_url")
            .is_some_and(|v| v.as_str() != Some(self.result.as_str()))
        {
            return Err(error(FalMediaCause::QueueUrls, Some(&self.id)));
        }
        let metric = value.get("metrics").and_then(|v| v.get("inference_time"));
        if metric.is_some_and(|v| !v.is_number()) {
            return Err(error(FalMediaCause::Json, Some(&self.id)));
        }
        for field in ["error", "error_type"] {
            if value
                .get(field)
                .is_some_and(|v| !v.is_null() && !v.is_string())
            {
                return Err(error(FalMediaCause::Json, Some(&self.id)));
            }
        }
        // A status body may omit the request id; the status URL is already confined to this
        // request, so an absent id is this request. A different id is still refused.
        let observed_id = value
            .get("request_id")
            .and_then(Value::as_str)
            .unwrap_or_else(|| self.id.as_str());
        let observation = classify_fal_status_response(
            response.status,
            &self.id,
            Some(observed_id),
            value.get("status").and_then(Value::as_str),
            value.get("error_type").and_then(Value::as_str),
            value.get("error").and_then(Value::as_str),
            metric.and_then(Value::as_f64),
        )
        .map_err(|_| error(FalMediaCause::Status, Some(&self.id)).with_http(&http))?;
        self.completed = matches!(observation, FalQueueObservation::Completed { .. });
        Ok(observation)
    }

    pub async fn cancel(
        &mut self,
        owner: RequestOwnerState<'_, RequestBasis<Semantic>>,
        cancellation: impl Future<Output = ()>,
    ) -> Result<FalCancellationObservation, FalMediaError> {
        let deadline = self.validate(&owner)?;
        let response = self
            .provider
            .execute(
                QueueCall::Cancel,
                queue_path(&self.cancel, self.provider.config.fixture_api)?,
                Vec::new(),
                deadline,
                cancellation,
                Some(&self.id),
            )
            .await?;
        let value = parse_json(&response, Some(&self.id))?;
        if value
            .get("request_id")
            .is_some_and(|v| v.as_str() != Some(self.id.as_str()))
        {
            return Err(error(FalMediaCause::QueueIdentity, Some(&self.id)));
        }
        let observation = match (response.status, value.get("status").and_then(Value::as_str)) {
            (202, Some("CANCELLATION_REQUESTED")) => FalCancellationObservation::Requested,
            (400, Some("ALREADY_COMPLETED")) => FalCancellationObservation::AlreadyCompleted,
            (404, Some("NOT_FOUND")) => FalCancellationObservation::NotFound,
            _ => FalCancellationObservation::Unknown,
        };
        self.completed = false;
        Ok(observation)
    }
}

impl<'a, Semantic: Eq> FalMediaJob<'a, Semantic> {
    /// Consumes this local result-fetch capability once. A failure retains remote identity.
    pub async fn result(
        self,
        owner: RequestOwnerState<'_, RequestBasis<Semantic>>,
        cancellation: impl Future<Output = ()>,
    ) -> Result<PreparedFalMediaResponse<'a, Semantic>, FalMediaError> {
        let deadline = self.validate(&owner)?;
        if !self.completed {
            return Err(error(FalMediaCause::NotCompleted, Some(&self.id)));
        }
        let start = tokio::time::Instant::now();
        tokio::pin!(cancellation);
        let response = self
            .provider
            .execute(
                QueueCall::Result,
                queue_path(&self.result, self.provider.config.fixture_api)?,
                Vec::new(),
                deadline,
                cancellation.as_mut(),
                Some(&self.id),
            )
            .await?;
        let http = http_facts(&response, &self.provider.credential);
        if response.status != 200 {
            return Err(error(FalMediaCause::Status, Some(&self.id)).with_http(&http));
        }
        let value =
            parse_json(&response, Some(&self.id)).map_err(|failure| failure.with_http(&http))?;
        if value
            .get("request_id")
            .is_some_and(|v| v.as_str() != Some(self.id.as_str()))
            || value.get("error").is_some()
            || value.get("error_type").is_some()
        {
            return Err(error(FalMediaCause::QueueIdentity, Some(&self.id)).with_http(&http));
        }
        let files = output_files(&value, &self.expected, &self.id)?;
        let maximum = self.provider.http.limits().maximum_response_bytes;
        let mut retained = response.body.len();
        let mut outputs = Vec::with_capacity(files.len());
        let mut quantity = 0u128;
        for file in files {
            let elapsed = owner.elapsed.checked_add(start.elapsed()).ok_or_else(|| {
                error(
                    FalMediaCause::Owner(RequestError::DeadlineExceeded),
                    Some(&self.id),
                )
            })?;
            self.request
                .validate_current(RequestOwnerState {
                    current: owner.current,
                    elapsed,
                    cancelled: owner.cancelled,
                })
                .map_err(|r| error(FalMediaCause::Owner(r), Some(&self.id)))?;
            let remaining = maximum.checked_sub(retained).ok_or_else(|| {
                error(
                    FalMediaCause::Transport(NativeHttpCause::ResponseTooLarge),
                    Some(&self.id),
                )
            })?;
            let body = self
                .provider
                .fetch
                .fetch(
                    &file.locator,
                    self.expected.mime(),
                    remaining,
                    self.request.binding().deadline.saturating_sub(elapsed),
                    cancellation.as_mut(),
                )
                .await
                .map_err(|cause| error(FalMediaCause::Transport(cause), Some(&self.id)))?;
            if file
                .metadata
                .get("file_size")
                .is_some_and(|v| v.as_u64() != Some(body.len() as u64))
            {
                return Err(error(FalMediaCause::Metadata, Some(&self.id)));
            }
            retained = retained.checked_add(body.len()).ok_or_else(|| {
                error(
                    FalMediaCause::Transport(NativeHttpCause::ResponseTooLarge),
                    Some(&self.id),
                )
            })?;
            let (body, facts) = match &self.expected {
                ExpectedMedia::Video(profile) if allows_audio_track(&profile.model) => {
                    inspect_mp4_tracks(&body, Mp4Audio::Allowed).map(|(facts, _)| (body, facts))
                }
                ExpectedMedia::Video(_) => inspect_mp4(&body).map(|facts| (body, facts)),
                ExpectedMedia::Sound(_, _) => inspect_wave(&body).map(|facts| (body, facts)),
            }
            .map_err(|cause| error(FalMediaCause::Container(cause), Some(&self.id)))?;
            let units = validate_output(&self.expected, &file.metadata, facts, &self.id)?;
            quantity = quantity
                .checked_add(units)
                .ok_or_else(|| error(FalMediaCause::UsageOverrun, Some(&self.id)))?;
            outputs.push(EncodedFalMedia { bytes: body, facts });
        }
        let usage = Usage::new(quantity, self.provider.config.family.unit());
        if quantity > self.request.limits().max_usage().quantity() {
            return Err(FalMediaError {
                cause: FalMediaCause::UsageOverrun,
                request_id: Some(self.id),
                observed_usage: Some(usage),
                http: None,
            });
        }
        Ok(PreparedFalMediaResponse {
            request: self.request,
            id: self.id,
            usage,
            outputs,
        })
    }
}
