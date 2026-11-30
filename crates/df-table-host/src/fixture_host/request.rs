//! The bodies and replies of the fixture host's dev routes (`routes`). Every reply is a
//! `DevReply` of the value below or of a [`FixtureRouteError`].

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Mode;
use super::barrier::BarrierEvent;
use super::rows::Face;
use super::tape::TapeKey;
use crate::dev_http::{BodyError, RouteError};

/// `POST path::BARRIERS`: the events after `after`, waiting up to `wait_ms` for the first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BarrierQuery {
    #[serde(default)]
    pub after: u64,
    #[serde(default)]
    pub wait_ms: u64,
}

/// The events the host noted after the query's `after`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Barriers {
    pub events: Vec<BarrierEvent>,
}

/// `POST path::ROW`: the action whose input is about to be released.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RowSet {
    pub row: u64,
}

/// A call whose parity facts were not the recorded call's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mismatch {
    pub key: TapeKey,
    pub recorded: Value,
    pub now: Value,
}

/// A number the check kit drew, with its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollNote {
    pub row: u64,
    pub occurrence: u32,
    pub bits: u64,
}

/// What the fixture host noted so far (`POST path::STATE`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FixtureReport {
    pub mode: Mode,
    pub row: u64,
    pub barriers: u64,
    /// Text calls answered.
    pub answered: u64,
    /// Calls on the tape.
    pub taped: u64,
    pub rolls: Vec<RollNote>,
    /// The faces the check kit rolled, with the row each fell in.
    pub faces: Vec<(u64, Face)>,
    /// Replay: calls the tape has no answer for.
    pub misses: Vec<TapeKey>,
    /// Replay: calls whose parity facts differ from the recorded ones.
    pub mismatches: Vec<Mismatch>,
    /// Replay: numbers drawn that the baseline never drew.
    pub missed_rolls: Vec<(u64, u32)>,
    /// Why the baseline could not be written, each time.
    pub failures: Vec<String>,
}

/// Why a route of the fixture host refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum FixtureRouteError {
    /// The host runs no fixture host (`DF_FIXTURE_HOST` is unset).
    NotInstalled,
    InvalidBody(BodyError),
}

impl From<BodyError> for FixtureRouteError {
    fn from(error: BodyError) -> Self {
        Self::InvalidBody(error)
    }
}

impl std::fmt::Display for FixtureRouteError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotInstalled => formatter.write_str("this host runs no fixture host"),
            Self::InvalidBody(error) => {
                write!(formatter, "the body is not valid: {}", error.detail)
            }
        }
    }
}

impl std::error::Error for FixtureRouteError {}

impl RouteError for FixtureRouteError {
    fn status(&self) -> StatusCode {
        match self {
            Self::NotInstalled => StatusCode::NOT_FOUND,
            Self::InvalidBody(error) => error.status(),
        }
    }
}
