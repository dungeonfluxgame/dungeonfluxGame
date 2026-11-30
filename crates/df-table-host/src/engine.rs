//! The owner actor of the table, over fake adapters, with its dev routes and command line (H0).
//!
//! `df-table` is pure; this is where its pieces run. One dedicated thread (`owner`) owns the real
//! `OwnerQueue`, the machine registry (the lobby and a minimal explore of C2) and the committed
//! table state. Inputs reach it through the queue's four lanes, run through the real machines with
//! the real ports backed by fake adapters (`adapters`: a scripted-style interpreter, rules owner,
//! narrator, seeded dice, the system clock and the broker of `crate::broker`), apply their effects,
//! and are saved by group commit (`commit`, the S1 decision). A view of the table comes from one
//! seam (`projection_adapter`) that the real projection of C5 replaces.
//!
//! The first playable path (H3) is the same machinery with a third machine: `setup::story_machines`
//! registers the lobby, the explore chained to the dialogue, and the dialogue, and
//! `EngineConfig::story` publishes each seat's standing buttons. `machine_io` serves the wire's
//! `MachineView` and takes its `MachineIntent` (`routes/play`, `cli/play`: the verbs `lobby`,
//! `scene start`, `wire` and `play`).
//!
//! The host owns every `.await`: `handle` is the bounded mailbox and the typed calls over it,
//! `routes` serves `/dev/engine/*` behind the host's guard, and `cli` parses and runs the verbs
//! `input`, `viable`, `dump`, `force`, `projection show`, `queue` and `describe` (plus the
//! broker's views) with the numbered answers of `format`. Every call is audited as one typed line
//! (`audit`), and every type that crosses the routes is in `report` and `request`.
//!
//! `turn` is the stand-in for the DM pipeline of C3: it runs one served input to its outcome with
//! the same shape the pipeline will have. Reading order: `setup`, `adapters`, `turn`, `commit`,
//! `owner` (with `submit`, `batch`, `reads`, `force`), `handle`, `routes`, `cli`.

pub mod adapters;
pub mod audit;
pub(crate) mod audit_fields;
mod broker_fields;
#[cfg(feature = "dev-surfaces")]
pub mod cli;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) mod cli;
pub mod commit;
pub mod committer;
pub mod extras;
pub mod fence;
mod format;
pub(crate) mod fresh_id;
pub mod handle;
pub mod jev;
mod labels;
pub mod limits;
pub mod machine_io;
mod owner;
pub mod projection_adapter;
pub mod replay;
pub mod report;
pub mod request;
#[cfg(feature = "dev-surfaces")]
pub mod routes;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) mod routes;
pub mod setup;
mod turn;
mod verb_set;

pub use self::broker_fields::SinkBrokerAudit;
#[cfg(feature = "dev-surfaces")]
pub use self::cli::play::{PlayCommand, parse_scene_start};
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) use self::cli::play::{PlayCommand, parse_scene_start};
pub use self::cli::{EngineCommand, help_text, parse as parse_verb, run, verb_usages};
pub use self::extras::Extras;
pub use self::handle::EngineHandle;
pub(crate) use self::handle::WorldLink;
pub use self::replay::{PendingReplay, ReplayError, Replayer};
#[cfg(feature = "dev-surfaces")]
pub use self::routes::router;

/// The verbs of the engine's command line, for the dispatch in `command::parse`.
#[cfg(feature = "dev-surfaces")]
pub use self::cli::VERBS;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) use self::cli::VERBS;

#[cfg(test)]
mod adapters_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod batch_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod cli_tests;
#[cfg(test)]
mod fence_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
pub(crate) mod fixtures;
#[cfg(all(test, feature = "dev-surfaces"))]
mod machine_io_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod observe_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod owner_tests;
#[cfg(test)]
mod report_tests;
#[cfg(test)]
mod request_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod routes_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod world_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod write_tests;
