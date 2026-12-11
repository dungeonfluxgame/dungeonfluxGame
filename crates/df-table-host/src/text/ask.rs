//! One question to the text service and the check of its answer: `TextRoute::ask`.
//!
//! A host feature that needs a model builds a `TextRequest` and a reader for its answer; `ask`
//! submits it under the feature's operation key, has the reader check a fresh answer, and tells
//! the service whether to keep it (a checked answer is qualified, an unchecked one is rejected and
//! never asked again under the same key). An answer the service already qualified replays through
//! the reader without a call. Every refusal is a [`TextAskError`] that names the service's closed
//! cause and, for an answer the reader refused, the reader's own error.

use std::fmt;

use df_ai::text::{TextOutcome, TextRequest, TextUsage, UnavailableReason};
use df_ai::text_attempts::{
    AttemptState, DurableTextError, OperationKey, Qualification, Submission, Verdict,
};

use super::codex_text::{GateClass, in_class};
use super::{
    ServiceReason, TextRoute, TextRuntime, TextServiceCause, estimate_text_supplier_micro_usd,
    profile_provider_model, text_usage_charge, with_pre_reserved_pool,
};
use crate::spend::{OwnedPoolReservation, SpendRefusal};

/// What the text service gave for a question: the reader's value, and whether it was a replay of
/// an answer the service had already qualified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked<T> {
    pub value: T,
    pub replayed: bool,
}

/// Supplier cost observed for one [`TextRoute::ask_metered`] call so cross-process callers (such
/// as `df-battle-host` narration) bill exact provider usage without duplicating token pricing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextCallBilling {
    pub provider: String,
    pub model: String,
    pub supplier_micro_usd: u64,
    /// `true` when the call reached the provider (even if the answer failed validation or timed
    /// out); `false` for cached replays or pre-egress refusals.
    pub billable: bool,
}

impl TextCallBilling {
    fn unbilled(profile: &str) -> Self {
        let (provider, model) = profile_provider_model(profile);
        Self {
            provider,
            model,
            supplier_micro_usd: 0,
            billable: false,
        }
    }

    fn from_usage_or_estimate(request: &TextRequest, usage: Option<&TextUsage>) -> Self {
        let profile = request.profile.as_str();
        let (provider, model, supplier_micro_usd) = match usage {
            Some(usage) => text_usage_charge(profile, usage),
            None => {
                let (provider, model) = profile_provider_model(profile);
                (provider, model, estimate_text_supplier_micro_usd(request))
            }
        };
        Self {
            provider,
            model,
            supplier_micro_usd,
            billable: true,
        }
    }
}

fn billing_for_submission(request: &TextRequest, submitted: &Submission) -> TextCallBilling {
    match submitted {
        Submission::Candidate { usage, .. } => {
            TextCallBilling::from_usage_or_estimate(request, usage.as_ref())
        }
        Submission::Settled {
            outcome,
            usage,
            replayed,
            ..
        } => {
            if !replayed
                && matches!(
                    outcome,
                    TextOutcome::Answered(_)
                        | TextOutcome::Deadline
                        | TextOutcome::Invalid
                        | TextOutcome::Unknown
                        | TextOutcome::Stale
                )
            {
                TextCallBilling::from_usage_or_estimate(request, usage.as_ref())
            } else {
                TextCallBilling::unbilled(request.profile.as_str())
            }
        }
        Submission::Unknown => TextCallBilling::from_usage_or_estimate(request, None),
        Submission::Rejected { .. } | Submission::InFlight | Submission::Cancelled => {
            TextCallBilling::unbilled(request.profile.as_str())
        }
    }
}

/// Why the text service gave no usable answer; `E` is the reader's own error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextAskError<E> {
    /// The service gave no answer: `cause` is one of the service's own (not the reader's), and
    /// `reason` what it reported behind it, when it reported one.
    Service {
        cause: TextServiceCause,
        reason: Option<ServiceReason>,
    },
    /// The reader refused a fresh answer; the answer was rejected.
    AnswerRefused(E),
    /// The reader refused an answer the service replayed.
    ReplayRefused(E),
}

impl<E: fmt::Display> TextAskError<E> {
    /// The closed cause of this failure and the reason or the reader's own sentence behind it,
    /// when there is one.
    pub fn service_cause(&self) -> (TextServiceCause, Option<String>) {
        match self {
            Self::Service { cause, reason } => {
                (*cause, reason.map(|reason| reason.key().to_owned()))
            }
            Self::AnswerRefused(error) => {
                (TextServiceCause::AnswerRefused, Some(error.to_string()))
            }
            Self::ReplayRefused(error) => {
                (TextServiceCause::ReplayRefused, Some(error.to_string()))
            }
        }
    }
}

fn service<E>(cause: TextServiceCause) -> TextAskError<E> {
    TextAskError::Service {
        cause,
        reason: None,
    }
}

fn with_reason<E>(cause: TextServiceCause, reason: ServiceReason) -> TextAskError<E> {
    TextAskError::Service {
        cause,
        reason: Some(reason),
    }
}

/// What the service reported when it refused a question before sending it.
fn refusal_reason(error: DurableTextError) -> ServiceReason {
    match error {
        DurableTextError::Refused(_) => ServiceReason::RequestRefused,
        DurableTextError::Conflict => ServiceReason::Conflict,
        DurableTextError::Store(_) => ServiceReason::Store,
        DurableTextError::Unauthorized => ServiceReason::Unauthorized,
        DurableTextError::UnknownOperation => ServiceReason::UnknownOperation,
    }
}

/// What the service reported when it settled a question without an answer.
fn outcome_reason(outcome: &TextOutcome) -> ServiceReason {
    match outcome {
        TextOutcome::Answered(_) | TextOutcome::Unknown => ServiceReason::Unknown,
        TextOutcome::Unavailable(UnavailableReason::Configuration) => ServiceReason::Configuration,
        TextOutcome::Unavailable(UnavailableReason::Authentication) => {
            ServiceReason::Authentication
        }
        TextOutcome::Unavailable(UnavailableReason::UnsafeTools) => ServiceReason::UnsafeTools,
        TextOutcome::Unavailable(UnavailableReason::Interrupted) => ServiceReason::Interrupted,
        TextOutcome::Deadline => ServiceReason::Deadline,
        TextOutcome::Invalid => ServiceReason::Invalid,
        TextOutcome::Stale => ServiceReason::Stale,
    }
}

/// What the service reported when it did not keep a checked answer.
fn not_kept_reason(kept: Result<Qualification, DurableTextError>) -> ServiceReason {
    match kept {
        Ok(Qualification::Rejected) => ServiceReason::Rejected,
        Ok(Qualification::NotACandidate) => ServiceReason::NotACandidate,
        Ok(Qualification::Qualified | Qualification::Stale) => ServiceReason::Stale,
        Err(error) => refusal_reason(error),
    }
}

impl TextRuntime {
    /// Submits `request` under `key` to the default route, after one `TEXT started` line.
    #[cfg(test)]
    pub(crate) async fn submit(
        &self,
        key: &OperationKey,
        request: &TextRequest,
    ) -> Result<Submission, DurableTextError> {
        self.default_route.submit(key, request).await
    }

    /// [`TextRoute::ask`] over the default route.
    pub async fn ask<T, E: fmt::Display>(
        &self,
        key: &OperationKey,
        request: &TextRequest,
        read: impl Fn(&serde_json::Value) -> Result<T, E>,
    ) -> Result<Asked<T>, TextAskError<E>> {
        self.default_route.ask(key, request, read).await
    }

    /// [`TextRoute::ask_metered`] over the default route, returning exact provider billing facts
    /// alongside the answer or refusal.
    pub async fn ask_metered<T, E: fmt::Display>(
        &self,
        key: &OperationKey,
        request: &TextRequest,
        read: impl Fn(&serde_json::Value) -> Result<T, E>,
    ) -> (Result<Asked<T>, TextAskError<E>>, TextCallBilling) {
        self.default_route.ask_metered(key, request, read).await
    }
}

impl TextRoute {
    /// Submits `request` under `key` to the service, after one `TEXT started` line naming the
    /// operation and its deadline. Every host feature submits through here.
    async fn submit(
        &self,
        key: &OperationKey,
        request: &TextRequest,
    ) -> Result<Submission, DurableTextError> {
        (self.record)(format!(
            "TEXT started purpose={} profile={} scope={} operation={} deadline_ms={}",
            request.purpose.key(),
            request.profile.as_str(),
            key.scope().as_str(),
            key.operation(),
            request.deadline.as_millis()
        ));
        // The operation's kind says whose wait the run is at the Codex gate.
        let class = GateClass::of_operation(key.operation());
        in_class(class, self.service.submit(key, request)).await
    }

    /// Atomically reserves session pool capacity before admitting a fresh text call when `key` is
    /// not already answered in the attempt store. Refusing here prevents caching an `Unavailable`
    /// outcome under `key`, so retrying the exact same request after topping up the pool succeeds.
    fn reserve_pool_before_submit<E>(
        &self,
        key: &OperationKey,
        request: &TextRequest,
    ) -> Result<Option<(OwnedPoolReservation, u64)>, TextAskError<E>> {
        let Some(spend) = &self.spend else {
            return Ok(None);
        };
        if matches!(
            self.store.state(key),
            Some(AttemptState::Settled {
                outcome: TextOutcome::Answered(_),
                ..
            })
        ) {
            return Ok(None);
        }
        let estimated = estimate_text_supplier_micro_usd(request);
        match spend.reserve_pool_owned(estimated) {
            Ok(reservation) => Ok(Some((reservation, estimated))),
            Err(refusal) => {
                (self.record)(format!(
                    "SPEND refused kind=text profile={} reason={refusal:?}",
                    request.profile.as_str()
                ));
                let reason = match refusal {
                    SpendRefusal::InsufficientPool { .. } => ServiceReason::InsufficientPool,
                    SpendRefusal::InvalidMargin(_) => ServiceReason::Configuration,
                };
                Err(with_reason(TextServiceCause::Refused, reason))
            }
        }
    }

    /// Asks the service `request` under `key` and reads its answer with `read`: a fresh answer
    /// that reads is qualified (kept), one that does not is rejected; an answer the service
    /// already qualified replays through `read` without a call.
    pub async fn ask<T, E: fmt::Display>(
        &self,
        key: &OperationKey,
        request: &TextRequest,
        read: impl Fn(&serde_json::Value) -> Result<T, E>,
    ) -> Result<Asked<T>, TextAskError<E>> {
        let reservation = self.reserve_pool_before_submit(key, request)?;
        let submitted = with_pre_reserved_pool(reservation, self.submit(key, request))
            .await
            .map_err(|error| with_reason(TextServiceCause::Refused, refusal_reason(error)))?;
        match submitted {
            Submission::Candidate { answer, .. } => match read(&answer) {
                Ok(value) => self.keep(key, request, value).await,
                Err(error) => {
                    // The rejection only stops this answer from being reused; the error below
                    // reports the failure either way, and the service records the verdict event.
                    let _ = self.service.qualify(key, request, Verdict::Rejected).await;
                    Err(TextAskError::AnswerRefused(error))
                }
            },
            Submission::Settled {
                outcome: TextOutcome::Answered(answer),
                replayed,
                ..
            } => read(&answer)
                .map(|value| Asked { value, replayed })
                .map_err(TextAskError::ReplayRefused),
            Submission::Settled { outcome, .. } => Err(with_reason(
                TextServiceCause::NoAnswer,
                outcome_reason(&outcome),
            )),
            Submission::Rejected { .. } => Err(service(TextServiceCause::RejectedBefore)),
            Submission::InFlight => Err(service(TextServiceCause::InFlight)),
            Submission::Unknown => Err(service(TextServiceCause::Lost)),
            Submission::Cancelled => Err(service(TextServiceCause::Cancelled)),
        }
    }

    /// Like [`Self::ask`], also returning [`TextCallBilling`] describing whether the call reached
    /// the provider and the exact supplier cost (even when validation fails or the call timed out).
    pub async fn ask_metered<T, E: fmt::Display>(
        &self,
        key: &OperationKey,
        request: &TextRequest,
        read: impl Fn(&serde_json::Value) -> Result<T, E>,
    ) -> (Result<Asked<T>, TextAskError<E>>, TextCallBilling) {
        let reservation = match self.reserve_pool_before_submit(key, request) {
            Ok(reservation) => reservation,
            Err(error) => {
                return (
                    Err(error),
                    TextCallBilling::unbilled(request.profile.as_str()),
                );
            }
        };
        let submitted = match with_pre_reserved_pool(reservation, self.submit(key, request)).await {
            Ok(submitted) => submitted,
            Err(error) => {
                return (
                    Err(with_reason(
                        TextServiceCause::Refused,
                        refusal_reason(error),
                    )),
                    TextCallBilling::unbilled(request.profile.as_str()),
                );
            }
        };
        let billing = billing_for_submission(request, &submitted);
        let result = match submitted {
            Submission::Candidate { answer, .. } => match read(&answer) {
                Ok(value) => self.keep(key, request, value).await,
                Err(error) => {
                    let _ = self.service.qualify(key, request, Verdict::Rejected).await;
                    Err(TextAskError::AnswerRefused(error))
                }
            },
            Submission::Settled {
                outcome: TextOutcome::Answered(answer),
                replayed,
                ..
            } => read(&answer)
                .map(|value| Asked { value, replayed })
                .map_err(TextAskError::ReplayRefused),
            Submission::Settled { outcome, .. } => Err(with_reason(
                TextServiceCause::NoAnswer,
                outcome_reason(&outcome),
            )),
            Submission::Rejected { .. } => Err(service(TextServiceCause::RejectedBefore)),
            Submission::InFlight => Err(service(TextServiceCause::InFlight)),
            Submission::Unknown => Err(service(TextServiceCause::Lost)),
            Submission::Cancelled => Err(service(TextServiceCause::Cancelled)),
        };
        (result, billing)
    }

    /// Tells the service to keep the checked answer `value`.
    async fn keep<T, E>(
        &self,
        key: &OperationKey,
        request: &TextRequest,
        value: T,
    ) -> Result<Asked<T>, TextAskError<E>> {
        match self.service.qualify(key, request, Verdict::Accepted).await {
            Ok(Qualification::Qualified) => Ok(Asked {
                value,
                replayed: false,
            }),
            other => Err(with_reason(
                TextServiceCause::NotKept,
                not_kept_reason(other),
            )),
        }
    }
}
