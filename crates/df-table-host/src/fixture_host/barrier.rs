//! Barrier events: what both runners go through, so a phone input is released at a fixed point.
//!
//! The table notes an event where it happens (`seat::talk::SeatTalk`): the table asks a seat
//! (`AskSet`), takes the seat's line (`LineTaken`), gives the seat a notice (`Notice`) and shows
//! a place (`PositionShown`). The harness releases input `n` when it has seen the ask of turn
//! `n`, so every answer precedes any deadline and the journey's auto-answer never fires in a
//! replay.

use serde::{Deserialize, Serialize};

/// One thing the table did that a phone input may wait for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "barrier", rename_all = "snake_case")]
pub enum Barrier {
    /// The table asked `seat` (a party ask names its first seat) something new: `ask` is the
    /// ask's id.
    AskSet { seat: u64, ask: u64 },
    /// The table took a line of `seat`'s: the answer to `ask` (none for talk).
    LineTaken { seat: u64, ask: Option<u64> },
    /// The table gave `seat` a word of its own, `text`.
    Notice { seat: u64, text: String },
    /// The table showed a new backdrop picture on the shared screen, the media named `place`.
    PositionShown { place: String },
}

/// A barrier with its order, its time and the row it fell in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BarrierEvent {
    /// The event's number among all of the run's, from 1.
    pub seq: u64,
    /// When it happened, in milliseconds since the Unix epoch.
    pub at_ms: u64,
    /// The row it fell in: the action the harness had released last.
    pub row: u64,
    #[serde(flatten)]
    pub barrier: Barrier,
}

impl Barrier {
    /// The event's name, for the audit line.
    pub fn key(&self) -> &'static str {
        match self {
            Self::AskSet { .. } => "ask_set",
            Self::LineTaken { .. } => "line_taken",
            Self::Notice { .. } => "notice",
            Self::PositionShown { .. } => "position_shown",
        }
    }
}
