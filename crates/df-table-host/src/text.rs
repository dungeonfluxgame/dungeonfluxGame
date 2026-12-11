//! The host's composition of the text surface: one `df-ai` durable text service, its store, its
//! authority and its observer, over one of the host's private backends.
//!
//! A host feature that needs a model builds a `df_ai::text::TextRequest` (purpose, profile,
//! instructions, facts, schema, pictures) and submits it here under a scoped operation key; it
//! checks the candidate with its own rule and qualifies it. Nothing in the host calls a model any
//! other way. The store is in memory (the dev host has no database): one send per operation per
//! process, and a qualified answer replays without asking again; a rejected answer is never
//! regenerated under its key. Each event becomes one `TEXT` audit line of labels, ids and times,
//! never prompts, pictures or answers. Building the runtime writes `TEXT runtime` (the backend, its
//! profile and the variable to set when it is not configured), and each submission writes
//! `TEXT started` before the service decides whether to send.
//!
//! Layout: this module holds what every backend shares (the backend choice, environment reading,
//! the facts text and supplier usage); `responses_text` (OpenAI's Responses API) and `codex_text`
//! (the signed-in Codex CLI) hold only their own wire shapes. `DF_TEXT_BACKEND` picks one:
//! `responses` or `codex`; without it, Responses when an OpenAI key is set, else Codex.

mod ask;
mod cause;
pub mod codex_text;
mod limits;
mod model;
pub mod responses_text;

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use df_ai::text::{
    TextBackend, TextEvent, TextEventKind, TextObserver, TextOutcome, TextProfile, TextPurpose,
    TextReceipt, TextRequest, TextService, TextUsage, UnavailableReason,
};
use df_ai::text_attempts::{
    AttemptOwner, AttemptScope, Basis, DurableTextService, OperationKey, TextAuthority,
};
use df_ai::text_fixture::MemoryAttemptStore;
use df_campaign::table_link::descriptor::ProviderCapability;
use df_commerce::margin::{
    DEFAULT_PROFIT_MARGIN_BPS, ModelKind, apply_profit_margin, text_supplier_micro_usd,
};

use self::codex_text::{CodexRoute, CodexTextBackend};
use self::responses_text::{ResponsesRoute, ResponsesTextBackend};
use crate::environment;
use crate::spend::{
    OwnedPoolReservation, SessionSpendLedger, SpendCharge, format_spend_audit_line,
};

pub use self::ask::{Asked, TextAskError, TextCallBilling};
pub use self::cause::{ServiceReason, TextServiceCause};
pub use self::limits::{MAXIMUM_MODEL_ROUTES, TEXT_DEADLINE};
pub use self::model::{MAXIMUM_MODEL_BYTES, ModelCause, check_model};

/// The environment variable that picks the backend: `responses` or `codex`.
pub const BACKEND_VARIABLE: &str = "DF_TEXT_BACKEND";
/// The environment variables the Responses key is read from, in order.
pub const KEY_VARIABLES: [&str; 2] = ["DF_OPENAI_API_KEY", "OPENAI_API_KEY"];
/// The environment variable that picks the model for character identity.
pub const IDENTITY_MODEL_VARIABLE: &str = "DF_TEXT_IDENTITY_MODEL";
/// The environment variable that picks an explicit model for Codex CLI runs; when unset, Codex
/// uses its own signed-in ChatGPT default model.
pub const CODEX_MODEL_VARIABLE: &str = "DF_TEXT_CODEX_MODEL";
/// The environment variable that picks the model for persona calls only; without it, Responses
/// uses [`DEFAULT_IDENTITY_MODEL`] (GPT-6 Luna) while Codex uses its own default model. A request
/// can still name its own model, such as a smarter one.
pub const PERSONA_MODEL_VARIABLE: &str = "DF_TEXT_PERSONA_MODEL";
/// The cheap vision model the project prices (`content/pricing.json`): GPT-6 Luna. Responses uses
/// it unless `IDENTITY_MODEL_VARIABLE` says otherwise; Codex uses its own default unless told.
pub const DEFAULT_IDENTITY_MODEL: &str = "gpt-6-luna";

/// The request's facts as the one line every backend sends them in.
pub(crate) fn facts_text(request: &TextRequest) -> String {
    format!("Facts (JSON): {}", request.facts)
}

/// A supplier's token counts as `TextUsage`. Unreported categories stay unknown, never zero;
/// without a supplier total the total is input plus output, and a sum that does not fit is
/// unknown rather than clamped.
pub(crate) fn usage_from(
    total: Option<u64>,
    input: Option<u64>,
    output: Option<u64>,
    cached_input: Option<u64>,
    reasoning_output: Option<u64>,
) -> Option<TextUsage> {
    let total_tokens = match (total, input, output) {
        (Some(total), ..) => total,
        (None, Some(input), Some(output)) => input.checked_add(output)?,
        (None, Some(only), None) | (None, None, Some(only)) => only,
        (None, None, None) => return None,
    };
    Some(TextUsage {
        total_tokens,
        input_tokens: input,
        output_tokens: output,
        cached_input_tokens: cached_input,
        cache_write_tokens: None,
        reasoning_output_tokens: reasoning_output,
    })
}

/// Which of the host's adapters a runtime is built over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    Responses,
    Codex,
}

impl BackendKind {
    pub const ALL: [Self; 2] = [Self::Responses, Self::Codex];

    pub fn key(self) -> &'static str {
        match self {
            Self::Responses => "responses",
            Self::Codex => "codex",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// The adapter a host backend sends through: exactly one, chosen at start.
enum TextAdapter {
    Responses(ResponsesTextBackend),
    Codex(CodexTextBackend),
    /// The fixture host's judge (`DF_TEXT_BACKEND=fixture`).
    #[cfg(feature = "dev-surfaces")]
    Fixture(crate::fixture_host::judge::FixtureJudge),
    /// A script of answers, for the host's tests.
    #[cfg(test)]
    Scripted(Arc<df_ai::text_fixture::ScriptedBackend>),
}

/// The host's backend: one adapter, and the count of its calls under way.
pub struct HostTextBackend {
    adapter: TextAdapter,
    in_flight: Arc<AtomicUsize>,
    spend: Option<Arc<SessionSpendLedger>>,
    record: Arc<dyn Fn(String) + Send + Sync>,
}

/// Counts one backend call while it lasts; dropping it (the call ended or was dropped) uncounts
/// it.
struct InFlight<'a>(&'a AtomicUsize);

impl<'a> InFlight<'a> {
    fn enter(count: &'a AtomicUsize) -> Self {
        // Relaxed: the count orders no other data; a status read only shows it.
        count.fetch_add(1, Ordering::Relaxed);
        Self(count)
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Minimum estimated supplier cost in micro-dollars reserved before sending a text request.
const MIN_TEXT_RESERVATION_SUPPLIER_MICRO_USD: u64 = 100;
/// Conservative minimum expected output tokens used for pre-call pool reservation.
const MIN_TEXT_RESERVATION_OUTPUT_TOKENS: u64 = 1_024;
/// Higher output/reasoning token reservation floor for long-form prose generation purposes.
const LONG_FORM_RESERVATION_OUTPUT_TOKENS: u64 = 2_048;
/// Conservative input token estimate per attached vision image.
const ESTIMATED_TOKENS_PER_IMAGE: u64 = 1_500;

/// Estimates a conservative minimum supplier cost in micro-dollars for `request` before calling
/// the model, accounting for instructions, serialized facts and output schema, attached images,
/// and realistic output/reasoning token headroom.
pub fn estimate_text_supplier_micro_usd(request: &TextRequest) -> u64 {
    let profile = request.profile.as_str();
    let model = profile
        .rsplit_once(':')
        .map_or(profile, |(_, suffix)| suffix);
    let image_label_bytes: usize = request.images.iter().map(|img| img.label.len()).sum();
    let input_bytes = request
        .instructions
        .len()
        .saturating_add(request.facts.to_string().len())
        .saturating_add(request.output_schema.to_string().len())
        .saturating_add(image_label_bytes);
    let text_tokens = u64::try_from(input_bytes.div_ceil(4)).unwrap_or(u64::MAX);
    let image_tokens = u64::try_from(request.images.len())
        .unwrap_or(u64::MAX)
        .saturating_mul(ESTIMATED_TOKENS_PER_IMAGE);
    let est_input_tokens = text_tokens.saturating_add(image_tokens);
    let est_output_tokens = match request.purpose {
        TextPurpose::Storyteller | TextPurpose::SupportDraft => LONG_FORM_RESERVATION_OUTPUT_TOKENS,
        _ => MIN_TEXT_RESERVATION_OUTPUT_TOKENS,
    };
    text_supplier_micro_usd(model, est_input_tokens, 0, est_output_tokens)
        .max(MIN_TEXT_RESERVATION_SUPPLIER_MICRO_USD)
}

pub(crate) fn profile_provider_model(profile: &str) -> (String, String) {
    let (provider, model) = profile.split_once(':').unwrap_or((profile, profile));
    (provider.to_owned(), model.to_owned())
}

/// Computes `(provider, model, supplier_micro_usd)` for a completed text call's reported usage.
/// When `output_tokens` is omitted, derives it from `total_tokens - input_tokens` (when
/// `input_tokens` was reported) and `reasoning_output_tokens` so output spend is never dropped.
pub fn text_usage_charge(profile: &str, usage: &TextUsage) -> (String, String, u64) {
    let (provider, model) = profile_provider_model(profile);
    let input_tokens = usage.input_tokens.unwrap_or(usage.total_tokens);
    let cached_tokens = usage.cached_input_tokens.unwrap_or(0);
    let output_tokens = usage.output_tokens.unwrap_or_else(|| {
        let inferred = match usage.input_tokens {
            Some(input) => usage.total_tokens.saturating_sub(input),
            None => 0,
        };
        inferred.max(usage.reasoning_output_tokens.unwrap_or(0))
    });
    let supplier_micro_usd =
        text_supplier_micro_usd(&model, input_tokens, cached_tokens, output_tokens);
    (provider, model, supplier_micro_usd)
}

tokio::task_local! {
    /// Pool reservation acquired by `TextRoute::ask` / `ask_metered` before durable admission,
    /// consumed by `HostTextBackend::complete` so insufficient-pool refusals never poison the
    /// attempt store and concurrent calls never double-reserve.
    static PRE_RESERVED_POOL: Mutex<Option<(OwnedPoolReservation, u64)>>;
}

/// Runs `work` with a pre-acquired pool reservation visible to `HostTextBackend::complete`.
/// Boxed to keep axum handler futures shallow enough for rustc's default `Send` recursion limit.
pub(super) fn with_pre_reserved_pool<'a, T: 'a>(
    reservation: Option<(OwnedPoolReservation, u64)>,
    work: impl Future<Output = T> + Send + 'a,
) -> std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>> {
    match reservation {
        Some(reserved) => Box::pin(PRE_RESERVED_POOL.scope(Mutex::new(Some(reserved)), work)),
        None => Box::pin(work),
    }
}

fn take_pre_reserved_pool() -> Option<(OwnedPoolReservation, u64)> {
    PRE_RESERVED_POOL
        .try_with(|slot| slot.lock().unwrap_or_else(PoisonError::into_inner).take())
        .ok()
        .flatten()
}

impl TextBackend for HostTextBackend {
    async fn complete(&self, request: &TextRequest) -> TextReceipt {
        let reservation = if let Some(reserved) = take_pre_reserved_pool() {
            Some(reserved)
        } else if let Some(spend) = &self.spend {
            let estimated = estimate_text_supplier_micro_usd(request);
            match spend.reserve_pool_owned(estimated) {
                Ok(reservation) => Some((reservation, estimated)),
                Err(refusal) => {
                    (self.record)(format!(
                        "SPEND refused kind=text profile={} reason={refusal:?}",
                        request.profile.as_str()
                    ));
                    return TextReceipt::from(TextOutcome::Unavailable(
                        UnavailableReason::Interrupted,
                    ));
                }
            }
        } else {
            None
        };
        let _counted = InFlight::enter(&self.in_flight);
        let receipt = match &self.adapter {
            TextAdapter::Responses(backend) => backend.complete(request).await,
            TextAdapter::Codex(backend) => backend.complete(request).await,
            #[cfg(feature = "dev-surfaces")]
            TextAdapter::Fixture(backend) => backend.complete(request).await,
            #[cfg(test)]
            TextAdapter::Scripted(backend) => backend.complete(request).await,
        };
        if let Some((reservation, estimated)) = reservation {
            match &receipt.outcome {
                TextOutcome::Answered(_)
                | TextOutcome::Invalid
                | TextOutcome::Deadline
                | TextOutcome::Unknown
                | TextOutcome::Stale => {
                    // Bill actual supplier usage when reported; otherwise commit the conservative
                    // pre-call estimate so missing usage or post-egress timeouts/unknown outcomes
                    // never bypass pool billing.
                    let (provider, model, supplier_micro_usd) = match &receipt.usage {
                        Some(usage) => text_usage_charge(request.profile.as_str(), usage),
                        None => {
                            let (provider, model) =
                                profile_provider_model(request.profile.as_str());
                            (provider, model, estimated)
                        }
                    };
                    let (entry, balance) = reservation.commit(SpendCharge {
                        kind: ModelKind::Text,
                        provider,
                        model,
                        supplier_micro_usd,
                        seat: None,
                    });
                    (self.record)(format_spend_audit_line(&entry, balance));
                }
                TextOutcome::Unavailable(_) => {
                    reservation.release();
                }
            }
        }
        receipt
    }
}

/// Which backend a runtime is built over, and with what route (none: unconfigured).
#[derive(Clone)]
pub enum BackendChoice {
    Responses(Option<ResponsesRoute>),
    Codex(Option<CodexRoute>),
    /// The fixture host's judge, answering every request from its script or tape.
    #[cfg(feature = "dev-surfaces")]
    Fixture(Arc<crate::fixture_host::FixtureHost>),
    /// A script of answers and the model it is asked for, for the host's tests.
    #[cfg(test)]
    Scripted(Arc<df_ai::text_fixture::ScriptedBackend>, Option<String>),
}

impl BackendChoice {
    /// Pure backend selection policy used by [`Self::from_environment`].
    fn select(
        env_allowed: bool,
        backend_var: Option<&str>,
        key: Option<Zeroizing<String>>,
        identity_model: Option<String>,
        codex_model: Option<String>,
        build_codex: impl FnOnce(Option<String>) -> Option<CodexRoute>,
    ) -> Self {
        let responses = |key: Option<Zeroizing<String>>| {
            Self::Responses(key.map(|key| {
                ResponsesRoute {
                    model: identity_model
                        .clone()
                        .unwrap_or_else(|| DEFAULT_IDENTITY_MODEL.to_owned()),
                    key: key.into(),
                }
            }))
        };
        if !env_allowed {
            return responses(key);
        }
        let codex = || Self::Codex(build_codex(codex_model.or_else(|| identity_model.clone())));
        match backend_var {
            Some("codex") => codex(),
            Some("responses") => responses(key),
            _ if key.is_some() => responses(key),
            _ => codex(),
        }
    }

    /// The choice this process's environment gives (see the module documentation).
    pub fn from_environment() -> Self {
        #[cfg(feature = "dev-surfaces")]
        if environment::text(BACKEND_VARIABLE).as_deref() == Some(crate::fixture_host::BACKEND_NAME)
            && let Some(host) = crate::fixture_host::installed()
        {
            return Self::Fixture(host);
        }
        // Placed production hosts talk strictly to the Responses API with the descriptor's key
        // and never to a local Codex executable (5.1). Standalone hosts that explicitly opt into
        // `DF_TABLE_ENV_CREDENTIALS=true` (e.g. alpha testing) may choose `DF_TEXT_BACKEND=codex`.
        Self::select(
            cfg!(feature = "dev-surfaces") || crate::credentials::env_credentials_enabled(),
            environment::text(BACKEND_VARIABLE).as_deref(),
            crate::credentials::key(ProviderCapability::Text),
            environment::text(IDENTITY_MODEL_VARIABLE),
            environment::text(CODEX_MODEL_VARIABLE),
            CodexRoute::from_environment,
        )
    }

    /// This choice over `model` instead of its own: the same backend, key and executable.
    fn with_model(&self, model: &str) -> Self {
        match self {
            Self::Responses(route) => Self::Responses(route.as_ref().map(|route| ResponsesRoute {
                model: model.to_owned(),
                key: route.key.clone(),
            })),
            Self::Codex(route) => Self::Codex(route.as_ref().map(|route| CodexRoute {
                model: Some(model.to_owned()),
                ..route.clone()
            })),
            #[cfg(feature = "dev-surfaces")]
            Self::Fixture(host) => Self::Fixture(Arc::clone(host)),
            #[cfg(test)]
            Self::Scripted(script, _) => Self::Scripted(Arc::clone(script), Some(model.to_owned())),
        }
    }

    /// The profile label requests go under: backend and model, so answers of different models
    /// never replay for one another.
    fn profile_label(&self) -> String {
        match self {
            Self::Responses(route) => format!(
                "responses:{}",
                route
                    .as_ref()
                    .map_or(DEFAULT_IDENTITY_MODEL, |route| route.model.as_str())
            ),
            Self::Codex(route) => match route.as_ref().and_then(|route| route.model.as_deref()) {
                Some(model) => format!("codex:{model}"),
                None => "codex".to_owned(),
            },
            #[cfg(feature = "dev-surfaces")]
            Self::Fixture(_) => "fixture".to_owned(),
            #[cfg(test)]
            Self::Scripted(_, model) => match model {
                Some(model) => format!("scripted:{model}"),
                None => "scripted".to_owned(),
            },
        }
    }

    fn is_configured(&self) -> bool {
        match self {
            Self::Responses(route) => route.is_some(),
            Self::Codex(route) => route.is_some(),
            #[cfg(feature = "dev-surfaces")]
            Self::Fixture(_) => true,
            #[cfg(test)]
            Self::Scripted(..) => true,
        }
    }

    fn kind(&self) -> BackendKind {
        match self {
            Self::Responses(_) => BackendKind::Responses,
            Self::Codex(_) => BackendKind::Codex,
            #[cfg(feature = "dev-surfaces")]
            Self::Fixture(_) => BackendKind::Codex,
            #[cfg(test)]
            Self::Scripted(..) => BackendKind::Codex,
        }
    }

    /// The model identity questions name: the route's, Responses' default, or none (Codex's own).
    fn identity_model(&self) -> Option<String> {
        match self {
            Self::Responses(route) => Some(
                route
                    .as_ref()
                    .map_or(DEFAULT_IDENTITY_MODEL, |route| route.model.as_str())
                    .to_owned(),
            ),
            Self::Codex(route) => route.as_ref().and_then(|route| route.model.clone()),
            #[cfg(feature = "dev-surfaces")]
            Self::Fixture(_) => None,
            #[cfg(test)]
            Self::Scripted(_, model) => model.clone(),
        }
    }

    /// The one variable to set when the choice is not configured.
    fn missing_variable(&self) -> &'static str {
        match self {
            Self::Responses(_) => KEY_VARIABLES[1],
            Self::Codex(_) => codex_text::EXECUTABLE_VARIABLE,
            #[cfg(feature = "dev-surfaces")]
            Self::Fixture(_) => "",
            #[cfg(test)]
            Self::Scripted(..) => "",
        }
    }

    /// What to set when the choice is not configured, naming the variables this module reads.
    fn missing(&self) -> String {
        match self {
            #[cfg(not(feature = "dev-surfaces"))]
            Self::Responses(_) => "the start descriptor carried no text key".to_owned(),
            #[cfg(feature = "dev-surfaces")]
            Self::Responses(_) => {
                let [named_key, plain_key] = KEY_VARIABLES;
                format!(
                    "no OpenAI key in the host's environment: \
                     set {plain_key} (or {named_key}), or {BACKEND_VARIABLE}=codex"
                )
            }
            Self::Codex(_) => format!(
                "no Codex executable: set {} to the signed-in codex.exe, or put codex on the path",
                codex_text::EXECUTABLE_VARIABLE
            ),
            #[cfg(feature = "dev-surfaces")]
            Self::Fixture(_) => String::new(),
            #[cfg(test)]
            Self::Scripted(..) => String::new(),
        }
    }

    fn into_backend(
        self,
        record: Arc<dyn Fn(String) + Send + Sync>,
        in_flight: Arc<AtomicUsize>,
        spend: Option<Arc<SessionSpendLedger>>,
    ) -> HostTextBackend {
        let adapter = match self {
            Self::Responses(route) => TextAdapter::Responses(ResponsesTextBackend::new(route)),
            Self::Codex(route) => {
                TextAdapter::Codex(CodexTextBackend::new(route, Arc::clone(&record)))
            }
            #[cfg(feature = "dev-surfaces")]
            Self::Fixture(host) => {
                TextAdapter::Fixture(crate::fixture_host::judge::FixtureJudge::new(host))
            }
            #[cfg(test)]
            Self::Scripted(script, _) => TextAdapter::Scripted(script),
        };
        HostTextBackend {
            adapter,
            in_flight,
            spend,
            record,
        }
    }
}

/// One basis per run of the host: the owner holds every operation it starts until it stops.
pub struct ProcessAuthority {
    basis: Basis,
}

impl TextAuthority for ProcessAuthority {
    fn current_basis(&self, _: &OperationKey) -> impl Future<Output = Option<Basis>> + Send {
        std::future::ready(Some(self.basis))
    }
}

/// Turns each text event into one audit line and emits fallback spend telemetry when no
/// session spend ledger is attached to the backend.
pub struct LineObserver {
    record: Arc<dyn Fn(String) + Send + Sync>,
    billed_in_backend: bool,
}

/// A token count as a line writes it: the number, or `-` when the supplier did not report it.
fn tokens(count: Option<u64>) -> String {
    count.map_or_else(|| "-".to_owned(), |count| count.to_string())
}

/// The line of one text event: its kind, labels, time, which submit it is and the tokens its call
/// reported, then the operation and the closed reason when it has them.
pub(crate) fn event_line(event: &TextEvent) -> String {
    let usage = event.usage.as_ref();
    let mut line = format!(
        concat!(
            "TEXT {} purpose={} profile={} output={} duration_ms={} attempt={} tokens_in={} ",
            "tokens_out={} tokens_cached={}"
        ),
        event.kind.key(),
        event.purpose.key(),
        event.profile.as_str(),
        event.output_name,
        event.elapsed.as_millis(),
        event.attempt,
        tokens(usage.and_then(|usage| usage.input_tokens)),
        tokens(usage.and_then(|usage| usage.output_tokens)),
        tokens(usage.and_then(|usage| usage.cached_input_tokens))
    );
    if let (Some(scope), Some(operation)) = (&event.scope, &event.operation) {
        line.push_str(&format!(" scope={scope} operation={operation}"));
    }
    if let Some(reason) = event.kind.reason() {
        line.push_str(&format!(" reason={reason}"));
    }
    line
}

impl TextObserver for LineObserver {
    fn observe(&self, event: &TextEvent) {
        (self.record)(event_line(event));
        if !self.billed_in_backend
            && matches!(event.kind, TextEventKind::Answered | TextEventKind::Invalid)
            && let Some(usage) = &event.usage
        {
            let (provider, model, supplier_micro_usd) =
                text_usage_charge(event.profile.as_str(), usage);
            if let Ok(billed) = apply_profit_margin(supplier_micro_usd, DEFAULT_PROFIT_MARGIN_BPS) {
                (self.record)(format!(
                    "SPEND kind=text provider={provider} model={model} supplier_micro_usd={} \
                     margin_bps={} margin_micro_usd={} billed_micro_usd={}",
                    billed.supplier_micro_usd,
                    billed.margin_bps,
                    billed.margin_micro_usd,
                    billed.billed_micro_usd,
                ));
            }
        }
    }
}

/// The durable text service the host's features submit to.
pub type HostTextService = DurableTextService<
    HostTextBackend,
    Arc<MemoryAttemptStore>,
    Arc<ProcessAuthority>,
    LineObserver,
>;

/// One text service over one model: the durable service, the profile its requests are made under
/// and the recorder of its `TEXT started` lines. `ask` and `submit` are in `ask`.
pub struct TextRoute {
    service: HostTextService,
    profile: TextProfile,
    record: Arc<dyn Fn(String) + Send + Sync>,
    spend: Option<Arc<SessionSpendLedger>>,
    store: Arc<MemoryAttemptStore>,
}

impl TextRoute {
    /// The profile (backend and model) this route's requests are made under.
    pub fn profile(&self) -> &TextProfile {
        &self.profile
    }

    /// Writes `line` through the recorder the route's own `TEXT` lines go through: an audit line
    /// about the asking itself (a judge that gave no reading), from code that holds only the
    /// route.
    pub(crate) fn record_line(&self, line: String) {
        (self.record)(line);
    }
}

/// What every route of a runtime shares: the recorder, the count of calls under way, and the
/// store, authority and owner, so a route for another model is the same service over another
/// adapter.
struct RouteParts {
    record: Arc<dyn Fn(String) + Send + Sync>,
    in_flight: Arc<AtomicUsize>,
    store: Arc<MemoryAttemptStore>,
    authority: Arc<ProcessAuthority>,
    owner: AttemptOwner,
    spend: Option<Arc<SessionSpendLedger>>,
}

impl RouteParts {
    fn route(&self, choice: BackendChoice, profile: TextProfile) -> TextRoute {
        let backend = choice.into_backend(
            Arc::clone(&self.record),
            Arc::clone(&self.in_flight),
            self.spend.clone(),
        );
        let service = DurableTextService::new(
            TextService::new(backend).with_observer(LineObserver {
                record: Arc::clone(&self.record),
                billed_in_backend: self.spend.is_some(),
            }),
            Arc::clone(&self.store),
            Arc::clone(&self.authority),
            self.owner,
        );
        TextRoute {
            service,
            profile,
            record: Arc::clone(&self.record),
            spend: self.spend.clone(),
            store: Arc::clone(&self.store),
        }
    }
}

/// The composed text surface of one host run: a route over the backend's default model, and one
/// route for each other model a request names, built on its first use.
pub struct TextRuntime {
    default_route: Arc<TextRoute>,
    other_routes: Mutex<HashMap<String, Arc<TextRoute>>>,
    choice: BackendChoice,
    persona_model: Option<String>,
    missing: Option<String>,
    kind: BackendKind,
    identity_model: Option<String>,
    missing_variable: Option<&'static str>,
    parts: RouteParts,
}

/// What a runtime is built over and how it stands, for the services report. It never holds a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextStatus {
    pub backend: BackendKind,
    pub profile: String,
    pub identity_model: Option<String>,
    /// The model persona calls use instead of the default, when `DF_TEXT_PERSONA_MODEL` says one.
    pub persona_model: Option<String>,
    /// The profile persona calls go under when they name no model: the persona model's, or the
    /// default's. None when the persona model is not a valid model name (persona calls refuse).
    pub persona_profile: Option<String>,
    pub configured: bool,
    /// The variable to set when the backend is not configured.
    pub missing: Option<&'static str>,
    /// Attempts the in-memory store keeps (one per operation asked this run).
    pub attempts_kept: usize,
    /// Backend calls under way.
    pub in_flight: usize,
}

fn owner_token() -> AttemptOwner {
    let mut bytes = [0_u8; 16];
    bytes[..4].copy_from_slice(&std::process::id().to_be_bytes());
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |elapsed| elapsed.as_nanos());
    bytes[4..].copy_from_slice(&nanos.to_be_bytes()[4..]);
    bytes[15] |= 1;
    AttemptOwner::new(bytes).unwrap_or_else(|| unreachable!("the last byte is never zero"))
}

impl TextRuntime {
    fn default_persona_model(choice: &BackendChoice, configured: Option<String>) -> Option<String> {
        configured.or_else(|| {
            matches!(choice, BackendChoice::Responses(_)).then(|| DEFAULT_IDENTITY_MODEL.to_owned())
        })
    }

    /// The text surface over the backend this process's environment chooses, with the persona
    /// model this process's environment names (falling back to GPT-6 Luna on Responses, or
    /// Codex's own default model on Codex).
    pub fn from_environment(record: Arc<dyn Fn(String) + Send + Sync>) -> Self {
        let choice = BackendChoice::from_environment();
        let persona_model =
            Self::default_persona_model(&choice, environment::text(PERSONA_MODEL_VARIABLE));
        Self::new(choice, record).with_persona_model(persona_model)
    }

    /// The text surface over `choice`.
    pub fn new(choice: BackendChoice, record: Arc<dyn Fn(String) + Send + Sync>) -> Self {
        let profile = TextProfile::new(&choice.profile_label())
            .or_else(|_| TextProfile::new("host"))
            .unwrap_or_else(|_| unreachable!("a short plain label is a valid profile"));
        let configured = choice.is_configured();
        let missing = (!configured).then(|| choice.missing());
        let missing_variable = (!configured).then(|| choice.missing_variable());
        let (kind, identity_model) = (choice.kind(), choice.identity_model());
        record(format!(
            "TEXT runtime backend={} profile={} configured={configured} missing={}",
            kind.key(),
            profile.as_str(),
            missing_variable.unwrap_or("-")
        ));
        let owner = owner_token();
        let mut basis = [1_u8; 32];
        basis[..16].copy_from_slice(owner.as_bytes());
        let parts = RouteParts {
            record,
            in_flight: Arc::new(AtomicUsize::new(0)),
            store: Arc::new(MemoryAttemptStore::default()),
            authority: Arc::new(ProcessAuthority { basis }),
            owner,
            spend: None,
        };
        let default_route = Arc::new(parts.route(choice.clone(), profile));
        Self {
            default_route,
            other_routes: Mutex::new(HashMap::new()),
            choice,
            persona_model: None,
            missing,
            kind,
            identity_model,
            missing_variable,
            parts,
        }
    }

    /// This runtime with `model` as the model persona calls use unless they name their own.
    #[must_use]
    pub fn with_persona_model(mut self, model: Option<String>) -> Self {
        self.persona_model = model;
        self
    }

    /// Attaches the shared [`SessionSpendLedger`] so every text call deducts billed cost
    /// (supplier + live profit margin) from the session pool and respects enforcement.
    #[must_use]
    pub fn with_spend(mut self, spend: Arc<SessionSpendLedger>) -> Self {
        self.parts.spend = Some(spend);
        let profile = self.default_route.profile.clone();
        self.default_route = Arc::new(self.parts.route(self.choice.clone(), profile));
        self.other_routes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self
    }

    /// The profile label of requests over `model`, when `model` is a valid model name: the
    /// backend's label with the model in it, which `TextProfile` accepts for any name
    /// [`check_model`] does.
    fn model_profile(&self, model: &str) -> Result<TextProfile, ModelCause> {
        check_model(model)?;
        TextProfile::new(&self.choice.with_model(model).profile_label())
            .map_err(|_| ModelCause::TooLong)
    }

    /// The route over `model`, built the first time it is asked for. A route is the same service
    /// over another model, under its own profile, so its answers never replay for another
    /// model's.
    pub fn route_for_model(&self, model: &str) -> Result<Arc<TextRoute>, ModelCause> {
        let profile = self.model_profile(model)?;
        let mut routes = self
            .other_routes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(route) = routes.get(model) {
            return Ok(Arc::clone(route));
        }
        if routes.len() >= MAXIMUM_MODEL_ROUTES {
            return Err(ModelCause::TooManyModels);
        }
        let route = Arc::new(self.parts.route(self.choice.with_model(model), profile));
        routes.insert(model.to_owned(), Arc::clone(&route));
        Ok(route)
    }

    /// The route a persona call goes through: `requested` model if it names one, else the
    /// persona model, else the default. On the Codex CLI backend, requests naming the Responses
    /// API default (`DEFAULT_IDENTITY_MODEL`) fall back to the persona model or Codex's own
    /// default so Codex is never passed an API-only model name.
    pub fn persona_route(&self, requested: Option<&str>) -> Result<Arc<TextRoute>, ModelCause> {
        let effective = match (&self.choice, requested) {
            (BackendChoice::Codex(_), Some(DEFAULT_IDENTITY_MODEL)) => {
                self.persona_model.as_deref()
            }
            (_, requested) => requested.or(self.persona_model.as_deref()),
        };
        match effective {
            Some(model) => self.route_for_model(model),
            None => Ok(Arc::clone(&self.default_route)),
        }
    }

    /// The backend, its profile and how it stands now.
    pub fn status(&self) -> TextStatus {
        let persona_profile = match self.persona_model.as_deref() {
            Some(model) => self
                .model_profile(model)
                .ok()
                .map(|profile| profile.as_str().to_owned()),
            None => Some(self.default_route.profile.as_str().to_owned()),
        };
        TextStatus {
            backend: self.kind,
            profile: self.default_route.profile.as_str().to_owned(),
            identity_model: self.identity_model.clone(),
            persona_model: self.persona_model.clone(),
            persona_profile,
            configured: self.missing.is_none(),
            missing: self.missing_variable,
            attempts_kept: self.parts.store.len(),
            in_flight: self.parts.in_flight.load(Ordering::Relaxed),
        }
    }

    pub fn service(&self) -> &HostTextService {
        &self.default_route.service
    }

    /// The profile (backend and model) character-identity requests are made under.
    pub fn identity_profile(&self) -> &TextProfile {
        &self.default_route.profile
    }

    /// What to set before asking, when the chosen backend is not configured.
    pub fn missing(&self) -> Option<&str> {
        self.missing.as_deref()
    }

    /// The operation key of a host feature's request: `scope` and an operation id.
    pub fn key(scope: &str, operation: &str) -> Option<OperationKey> {
        let scope = AttemptScope::new(scope).ok()?;
        OperationKey::new(&scope, operation).ok()
    }
}

#[cfg(test)]
mod text_tests;

#[cfg(test)]
mod billing_tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use serde_json::json;

    use df_ai::text::{
        TextBackend, TextOutcome, TextProfile, TextPurpose, TextReceipt, TextRequest,
        UnavailableReason,
    };
    use df_ai::text_fixture::ScriptedBackend;

    use super::{HostTextBackend, TextAdapter, estimate_text_supplier_micro_usd};
    use crate::spend::SessionSpendLedger;

    fn sample_request() -> TextRequest {
        TextRequest {
            purpose: TextPurpose::Storyteller,
            profile: TextProfile::new("openai:gpt-5.4").expect("valid profile"),
            instructions: "Tell a short tale.".to_owned(),
            facts: json!({ "place": "inn" }),
            output_name: "story".to_owned(),
            output_schema: json!({ "type": "object" }),
            deadline: std::time::Duration::from_secs(30),
            images: Vec::new(),
        }
    }

    fn backend_with(receipts: Vec<TextReceipt>, spend: Arc<SessionSpendLedger>) -> HostTextBackend {
        let calls = Arc::new(AtomicUsize::new(0));
        HostTextBackend {
            adapter: TextAdapter::Scripted(Arc::new(ScriptedBackend::new(receipts, calls))),
            in_flight: Arc::new(AtomicUsize::new(0)),
            spend: Some(spend),
            record: Arc::new(|_| {}),
        }
    }

    #[tokio::test]
    async fn missing_usage_answered_and_invalid_and_post_egress_timeout_commit_conservative_cost() {
        let dir = tempfile::tempdir().expect("tempdir");
        let spend = Arc::new(SessionSpendLedger::open(
            dir.path().join("session-pool.json"),
        ));
        spend.set_enforced(true);
        spend.set_account_balance("host", 10_000_000);
        spend.contribute("host", 1_000).expect("contribute");
        let starting_balance = spend.pool_balance_micro_usd();

        let request = sample_request();
        let estimated = estimate_text_supplier_micro_usd(&request);
        assert!(estimated > 0);

        let backend = backend_with(
            vec![
                // 1. Answered without usage metadata.
                TextReceipt {
                    outcome: TextOutcome::Answered(json!({ "ok": true })),
                    usage: None,
                },
                // 2. Invalid output without usage metadata.
                TextReceipt {
                    outcome: TextOutcome::Invalid,
                    usage: None,
                },
                // 3. Post-egress timeout (Deadline) without usage metadata.
                TextReceipt {
                    outcome: TextOutcome::Deadline,
                    usage: None,
                },
                // 4. Post-egress Unknown outcome without usage metadata.
                TextReceipt {
                    outcome: TextOutcome::Unknown,
                    usage: None,
                },
                // 5. Pre-egress Unavailable refusal releases reservation ($0 billed).
                TextReceipt {
                    outcome: TextOutcome::Unavailable(UnavailableReason::Configuration),
                    usage: None,
                },
            ],
            Arc::clone(&spend),
        );

        let r1 = backend.complete(&request).await;
        assert!(matches!(r1.outcome, TextOutcome::Answered(_)));
        let b1 = spend.pool_balance_micro_usd();
        assert!(
            b1 < starting_balance,
            "missing-usage Answered call must debit conservative estimate"
        );
        let single_debit = starting_balance - b1;

        let r2 = backend.complete(&request).await;
        assert!(matches!(r2.outcome, TextOutcome::Invalid));
        assert_eq!(spend.pool_balance_micro_usd(), b1 - single_debit);

        let r3 = backend.complete(&request).await;
        assert!(matches!(r3.outcome, TextOutcome::Deadline));
        assert_eq!(spend.pool_balance_micro_usd(), b1 - single_debit * 2);

        let r4 = backend.complete(&request).await;
        assert!(matches!(r4.outcome, TextOutcome::Unknown));
        assert_eq!(spend.pool_balance_micro_usd(), b1 - single_debit * 3);

        let before_unavail = spend.pool_balance_micro_usd();
        let r5 = backend.complete(&request).await;
        assert!(matches!(r5.outcome, TextOutcome::Unavailable(_)));
        assert_eq!(
            spend.pool_balance_micro_usd(),
            before_unavail,
            "pre-egress Unavailable must release reservation unbilled"
        );
        assert_eq!(spend.snapshot().entries.len(), 4);
    }

    #[tokio::test]
    async fn text_usage_infers_omitted_output_tokens_and_ask_metered_bills_malformed_answers() {
        use std::time::Duration;

        use df_ai::text::TextUsage;

        use super::{BackendChoice, TextAskError, TextRuntime, text_usage_charge};

        // Omitted output_tokens inferred from total - input (and reasoning_output_tokens).
        let inferred = TextUsage {
            total_tokens: 150_000,
            input_tokens: Some(100_000),
            output_tokens: None,
            cached_input_tokens: Some(0),
            cache_write_tokens: None,
            reasoning_output_tokens: Some(20_000),
        };
        // gpt-6-luna: 100k input ($0.01 = 10_000) + 50k inferred output ($0.025 = 25_000) = 35_000
        let (_, _, cost) = text_usage_charge("responses:gpt-6-luna", &inferred);
        assert_eq!(cost, 35_000);

        // ask_metered bills tokens even when the reader rejects a malformed answer, and skips
        // billing on cached replays.
        let calls = Arc::new(AtomicUsize::new(0));
        let script = Arc::new(ScriptedBackend::new(
            vec![
                TextReceipt {
                    outcome: TextOutcome::Answered(json!({ "wrong": true })),
                    usage: Some(TextUsage {
                        total_tokens: 110_000,
                        input_tokens: Some(100_000),
                        output_tokens: Some(10_000),
                        cached_input_tokens: Some(0),
                        cache_write_tokens: None,
                        reasoning_output_tokens: None,
                    }),
                },
                TextReceipt {
                    outcome: TextOutcome::Answered(json!({ "ok": true })),
                    usage: Some(TextUsage {
                        total_tokens: 110_000,
                        input_tokens: Some(100_000),
                        output_tokens: Some(10_000),
                        cached_input_tokens: Some(0),
                        cache_write_tokens: None,
                        reasoning_output_tokens: None,
                    }),
                },
            ],
            calls,
        ));
        let runtime = TextRuntime::new(
            BackendChoice::Scripted(script, Some("gpt-6-luna".to_owned())),
            Arc::new(|_| {}),
        );
        let req = TextRequest {
            purpose: TextPurpose::Storyteller,
            profile: runtime.identity_profile().clone(),
            instructions: "reply ok".to_owned(),
            facts: json!({ "turn": 1 }),
            output_name: "ok_shape".to_owned(),
            output_schema: json!({ "type": "object" }),
            deadline: Duration::from_secs(30),
            images: Vec::new(),
        };

        // Call 1: malformed answer refused by reader -> STILL billable for 15_000 micro-USD!
        let k1 = TextRuntime::key("audit", "malformed-1").unwrap();
        let (res1, bill1) = runtime
            .ask_metered(&k1, &req, |v| {
                v.get("ok").and_then(|b| b.as_bool()).ok_or("missing ok")
            })
            .await;
        assert!(matches!(
            res1,
            Err(TextAskError::AnswerRefused("missing ok"))
        ));
        assert!(bill1.billable);
        assert_eq!(bill1.supplier_micro_usd, 15_000);

        // Call 2: valid answer -> billable once; replay under same key -> NOT billed again.
        let k2 = TextRuntime::key("audit", "valid-1").unwrap();
        let (res2, bill2) = runtime
            .ask_metered(&k2, &req, |v| {
                v.get("ok").and_then(|b| b.as_bool()).ok_or("missing ok")
            })
            .await;
        assert!(res2.is_ok());
        assert!(bill2.billable);
        assert_eq!(bill2.supplier_micro_usd, 15_000);

        let (replay, bill_replay) = runtime
            .ask_metered(&k2, &req, |v| {
                v.get("ok").and_then(|b| b.as_bool()).ok_or("missing ok")
            })
            .await;
        assert!(replay.expect("replayed").replayed);
        assert!(!bill_replay.billable);
        assert_eq!(bill_replay.supplier_micro_usd, 0);
    }

    #[test]
    fn codex_backend_selection_respects_env_credentials_and_avoids_responses_default_model() {
        use std::path::PathBuf;

        use zeroize::Zeroizing;

        use super::codex_text::{CodexGate, CodexRoute};
        use super::{BackendChoice, BackendKind, DEFAULT_IDENTITY_MODEL, TextRuntime};

        let make_route = |model: Option<String>| {
            Some(CodexRoute {
                executable: PathBuf::from("/usr/local/bin/codex"),
                work_root: PathBuf::from("/var/lib/dungeonflux-table/codex-text-work"),
                model,
                gate: CodexGate::new(2),
            })
        };

        // Placed production host (`env_allowed = false`): locked strictly to Responses even if
        // `DF_TEXT_BACKEND=codex` is set.
        let placed = BackendChoice::select(
            false,
            Some("codex"),
            Some(Zeroizing::new("sk-placed".to_owned())),
            None,
            None,
            make_route,
        );
        assert_eq!(placed.kind(), BackendKind::Responses);
        assert_eq!(placed.profile_label(), "responses:gpt-6-luna");

        // Standalone alpha host (`env_allowed = true`): `DF_TEXT_BACKEND=codex` selects Codex with
        // no forced model override unless `DF_TEXT_CODEX_MODEL` / `DF_TEXT_IDENTITY_MODEL` is set.
        let alpha_codex = BackendChoice::select(
            true,
            Some("codex"),
            Some(Zeroizing::new("sk-unused".to_owned())),
            None,
            None,
            make_route,
        );
        assert_eq!(alpha_codex.kind(), BackendKind::Codex);
        assert_eq!(alpha_codex.profile_label(), "codex");
        assert_eq!(alpha_codex.identity_model(), None);

        // `TextRuntime` over Codex leaves `persona_model = None` when unset, and maps both `None`
        // and the Responses-only default `gpt-6-luna` onto Codex's own default route (`"codex"`).
        let persona_model = TextRuntime::default_persona_model(&alpha_codex, None);
        assert_eq!(persona_model, None);
        let runtime =
            TextRuntime::new(alpha_codex, Arc::new(|_| {})).with_persona_model(persona_model);
        assert_eq!(
            runtime.persona_route(None).unwrap().profile().as_str(),
            "codex"
        );
        assert_eq!(
            runtime
                .persona_route(Some(DEFAULT_IDENTITY_MODEL))
                .unwrap()
                .profile()
                .as_str(),
            "codex"
        );
        assert_eq!(
            runtime
                .persona_route(Some("gpt-5.4"))
                .unwrap()
                .profile()
                .as_str(),
            "codex:gpt-5.4"
        );

        // Explicit `DF_TEXT_CODEX_MODEL` override flows cleanly into the Codex route.
        let overridden = BackendChoice::select(
            true,
            Some("codex"),
            None,
            None,
            Some("gpt-5.4".to_owned()),
            make_route,
        );
        assert_eq!(overridden.kind(), BackendKind::Codex);
        assert_eq!(overridden.profile_label(), "codex:gpt-5.4");
        assert_eq!(overridden.identity_model().as_deref(), Some("gpt-5.4"));

        // Explicit `DF_TEXT_BACKEND=responses` keeps Responses API + `gpt-6-luna` persona default.
        let alpha_responses = BackendChoice::select(
            true,
            Some("responses"),
            Some(Zeroizing::new("sk-live".to_owned())),
            None,
            None,
            make_route,
        );
        assert_eq!(alpha_responses.kind(), BackendKind::Responses);
        assert_eq!(
            TextRuntime::default_persona_model(&alpha_responses, None).as_deref(),
            Some(DEFAULT_IDENTITY_MODEL)
        );
    }
}
