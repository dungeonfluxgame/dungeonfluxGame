//! The picture generator: `media generate`, a dev verb that makes one picture from a prompt
//! through the image service's Codex CLI backend and stores it in the media library (O.8, O.16).
//!
//! The host owns every `.await`. The backend is blocking (a Codex turn takes minutes and its
//! future cannot move between runtime threads), so the service runs it in a blocking task under a
//! named deadline (`DEFAULT_DEADLINE`, 15 minutes) and the job is a task of its own: a caller
//! that stops waiting does not cancel it. `df-table` stays pure; the only crate that calls a
//! provider is `df-imagery`, through `df_imagery::oneshot`, and only from `backend`.
//!
//! Reading order: `limits` (every bound), `model` (the purpose, the shape and the checked request),
//! `backend` (the trait, the Codex backend, its preconditions and its typed errors), `request`
//! (what crosses the route: the body, the jobs and `GenerateError`), `events` (what is recorded),
//! `service` (the job, the deadline, the storage), `routes` (`/dev/media/generate`), `cli` (the
//! grammar of the verb and its sending) and `format` (what it prints).
//!
//! What it does not do: it makes one picture for one request and keeps no budget (the audit line
//! records and never blocks), it does not retry or fall back to another provider, it stores a PNG
//! as a PNG (no encoder is reachable from the host), and it does not choose or judge pictures.

pub mod backend;
#[cfg(feature = "dev-surfaces")]
pub mod cli;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) mod cli;
pub mod events;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod format;
pub mod limits;
pub mod model;
pub mod request;
#[cfg(feature = "dev-surfaces")]
pub mod routes;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) mod routes;
pub mod service;

pub(crate) use self::backend::imagegen_required;
pub use self::backend::{
    ALLOW_NO_IMAGEGEN_VARIABLE, BackendError, BackendLimits, CodexBackend, CodexSettings,
    IMAGEGEN_INSUFFICIENT_POOL_MESSAGE, IMAGEGEN_MODERATION_REFUSED_MESSAGE,
    IMAGEGEN_UNAVAILABLE_MESSAGE, ImageBackend, OpenAiImageBackend, REQUIRE_IMAGEGEN_VARIABLE,
    SwitchedOff, backend_for, backend_from_environment, backend_of,
};
#[cfg(feature = "dev-surfaces")]
pub use self::cli::{MediaGenerate, run};
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) use self::cli::{MediaGenerate, run};
pub use self::events::ImageGenEvent;
pub use self::limits::{DEFAULT_DEADLINE, MAXIMUM_NAME_CHARS};
pub use self::model::{
    Aspect, AspectError, BackendRequest, GenerateRequestError, GeneratedImage, ImageRequest,
    Priority, Purpose, SheetPick, ThingReference,
};
pub use self::request::{
    BackendSwitch, BackendView, GenerateError, GenerateReply, GenerateRequest, JobState, JobView,
    PictureCause, Provenance, Sidecar,
};
#[cfg(feature = "dev-surfaces")]
pub use self::routes::{router, router_with};
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) use self::routes::{router, router_with};
pub use self::service::{ImageGenerator, Started};

#[cfg(test)]
mod backend_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod cli_tests;
#[cfg(test)]
mod events_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod fixtures;
#[cfg(test)]
mod model_tests;
#[cfg(test)]
mod request_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod routes_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod service_tests;
