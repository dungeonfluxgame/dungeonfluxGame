//! A baseline's script: the inputs a phone sends, the judge answers that make them mean what they
//! do, and the paired disposition of each action against the host.
//!
//! The script is the fixture's only source of meaning. The fixture judge never reads a line (no
//! string matching decides anything): each action says what the judge will answer for it, and the
//! record writes those answers to the tape, whose replay is the same answers again.
//!
//! **Dispositions** (the resolution of the F0 "must resolve" item, `planning/runner-slices/
//! F0-parity.md`). Every action carries exactly one: [`Disposition::Compare`] (every `equal`
//! field of the row is the same on both runners), [`Disposition::CompareThroughStub`] (a hostile
//! act: AD-10, intent, handler and roll equal, the stub host-only; the action's `end_stub` step
//! follows it before any other action, so no row is ever blocked), and
//! [`Disposition::TerminalDone`] (AD-8: the last action, a Done; bash's roam ends there and the
//! host's passes the turn, so the script ends there and nothing follows it).
//! [`Script::check`] refuses a list that breaks these rules.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::rows::Handler;

/// How one action's row is compared with the host's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    /// Every `equal` field is the same.
    Compare,
    /// A hostile act ends at the combat stub on the host (AD-10): intent, handler and roll are
    /// equal, everything else is reported, and `stub` is host-only.
    CompareThroughStub,
    /// The last action, a Done (AD-8): the script ends here on both runners.
    TerminalDone,
}

impl Disposition {
    pub const ALL: [Self; 3] = [Self::Compare, Self::CompareThroughStub, Self::TerminalDone];

    pub fn key(self) -> &'static str {
        match self {
            Self::Compare => "compare",
            Self::CompareThroughStub => "compare_through_stub",
            Self::TerminalDone => "terminal_done",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|disposition| disposition.key() == key)
    }
}

/// An accepted difference between bash and the host (A17's table) that changes how a row compares.
/// AD-1, AD-3, AD-8 and AD-10 change no field here: AD-1 and AD-3 differ in no row under
/// barriers, AD-8 is [`Disposition::TerminalDone`] and AD-10 is
/// [`Disposition::CompareThroughStub`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ad {
    /// Bash skips a walk sight that came `late`: `sights` is reported.
    Ad4,
    /// The journey voices the raw line in bash: `speech` and `visibility` are reported.
    Ad5,
    /// The painter's declare line is voiced whole in bash: `speech` and `visibility` are reported.
    Ad6,
    /// Bash drops an answer to a closed ask, the host offers it back: `notice` is reported.
    Ad9,
}

impl Ad {
    pub const ALL: [Self; 4] = [Self::Ad4, Self::Ad5, Self::Ad6, Self::Ad9];

    pub fn key(self) -> &'static str {
        match self {
            Self::Ad4 => "ad4",
            Self::Ad5 => "ad5",
            Self::Ad6 => "ad6",
            Self::Ad9 => "ad9",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|ad| ad.key() == key)
    }

    /// Whether the row field `field` is only reported under this AD.
    pub fn reports(self, field: &str) -> bool {
        match self {
            Self::Ad4 => field == "sights",
            Self::Ad5 | Self::Ad6 => matches!(field, "speech" | "visibility"),
            Self::Ad9 => field == "notice",
        }
    }
}

/// What a phone sends at an ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "input", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    /// A line of the player's words; `card` names the card's thing when it was tapped.
    Line {
        text: String,
        #[serde(default)]
        card: Option<String>,
    },
    /// An answer to the end-the-roam question.
    Confirm { yes: bool },
    /// The tap on Roll of the roll the table called for the hero, once the phone's view shows it:
    /// the host rolls the dice; the phone never names a number.
    Roll {},
}

/// One action of a script: its input, what the judge answers for it and how its row compares.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    /// The action's number, from 1: the row it is.
    pub n: u64,
    pub seat: u64,
    pub input: Input,
    /// Inputs the action's own asks take after the first (the confirm of a Done), in order.
    #[serde(default)]
    pub follow_ups: Vec<Input>,
    /// The handler the action is meant to reach.
    pub intends: Handler,
    /// Whether the action is a hostile act, which ends at the combat stub on the host.
    #[serde(default)]
    pub hostile: bool,
    /// The script's step after a hostile act, before any other action: the host ends its combat
    /// stub; bash does nothing.
    #[serde(default)]
    pub end_stub: bool,
    pub disposition: Disposition,
    #[serde(default)]
    pub ads: Vec<Ad>,
    /// What the judge answers in this row, by judge kind, one answer per occurrence in order.
    #[serde(default)]
    pub judges: BTreeMap<String, Vec<Value>>,
}

/// A baseline's script.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Script {
    /// The baseline's id (`R1`, `J3`, ..).
    pub id: String,
    /// The seed the list was generated from (0 for a hand-written list).
    pub seed: u64,
    /// The scenario's beats file, by repository path.
    pub beats: String,
    /// The initial snapshot's id (`S0`, `J0`, `D0`).
    pub snapshot: String,
    /// What the judge answers before the first action (row 0), by judge kind, in order.
    #[serde(default)]
    pub preparation: BTreeMap<String, Vec<Value>>,
    pub actions: Vec<Action>,
}

/// Why a script is not one the harness may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptError {
    pub cause: ScriptCause,
}

/// The closed reasons of a [`ScriptError`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptCause {
    /// The list is empty.
    NoActions,
    /// Action numbers are not 1, 2, 3, ..; the first one that is not.
    Numbering { at: usize },
    /// A Done before the last action, or a last action that is not a Done (AD-8).
    DoneNotLast { n: u64 },
    /// A hostile act that is not `compare_through_stub` with an `end_stub`, or a stub disposition
    /// on an act that is not hostile (AD-10).
    StubPairing { n: u64 },
    /// `terminal_done` on an action that is not the last.
    TerminalNotLast { n: u64 },
    /// The list has not the number of actions the baseline needs.
    Count { wanted: usize, found: usize },
}

impl fmt::Display for ScriptError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.cause {
            ScriptCause::NoActions => formatter.write_str("the script has no actions"),
            ScriptCause::Numbering { at } => {
                write!(formatter, "action {at} is not numbered in order from 1")
            }
            ScriptCause::DoneNotLast { n } => {
                write!(
                    formatter,
                    "action {n}: a Done is the last action and only it (AD-8)"
                )
            }
            ScriptCause::StubPairing { n } => write!(
                formatter,
                "action {n}: a hostile act is compare_through_stub with an end_stub, and only it \
                 is (AD-10)"
            ),
            ScriptCause::TerminalNotLast { n } => {
                write!(formatter, "action {n} is terminal_done and not the last")
            }
            ScriptCause::Count { wanted, found } => {
                write!(
                    formatter,
                    "the script has {found} actions, the baseline needs {wanted}"
                )
            }
        }
    }
}

impl std::error::Error for ScriptError {}

fn refused(cause: ScriptCause) -> ScriptError {
    ScriptError { cause }
}

impl Script {
    /// The answer the judge gives to the `occurrence`th call of `kind` in `row`: row 0 is the
    /// preparation, row `n` the action `n`. `None` when the script gives none.
    pub fn judged(&self, kind: &str, row: u64, occurrence: u32) -> Option<Value> {
        let answers = if row == 0 {
            self.preparation.get(kind)?
        } else {
            self.actions
                .iter()
                .find(|action| action.n == row)?
                .judges
                .get(kind)?
        };
        let place = usize::try_from(occurrence.checked_sub(1)?).ok()?;
        answers.get(place).cloned()
    }

    /// Whether the script answers the judge kind `kind` in `row` at all (row 0 is the preparation).
    pub fn answers(&self, kind: &str, row: u64) -> bool {
        match row {
            0 => self.preparation.contains_key(kind),
            _ => self
                .actions
                .iter()
                .any(|action| action.n == row && action.judges.contains_key(kind)),
        }
    }

    /// Whether the list obeys the rules of [`Disposition`]: numbered from 1, a Done only last and
    /// always last (AD-8), a hostile act paired with its stub step (AD-10), one disposition for
    /// every action.
    pub fn check(&self) -> Result<(), ScriptError> {
        let Some(last) = self.actions.last() else {
            return Err(refused(ScriptCause::NoActions));
        };
        for (index, action) in self.actions.iter().enumerate() {
            if action.n != index as u64 + 1 {
                return Err(refused(ScriptCause::Numbering { at: index + 1 }));
            }
            let is_last = action.n == last.n;
            if (action.intends == Handler::Done) != is_last {
                return Err(refused(ScriptCause::DoneNotLast { n: action.n }));
            }
            let terminal = action.disposition == Disposition::TerminalDone;
            if terminal && !is_last {
                return Err(refused(ScriptCause::TerminalNotLast { n: action.n }));
            }
            if is_last && !terminal {
                return Err(refused(ScriptCause::DoneNotLast { n: action.n }));
            }
            let stub = action.disposition == Disposition::CompareThroughStub;
            if action.hostile != stub || action.hostile != action.end_stub {
                return Err(refused(ScriptCause::StubPairing { n: action.n }));
            }
        }
        Ok(())
    }

    /// [`Self::check`] and that the list has `wanted` actions.
    pub fn check_count(&self, wanted: usize) -> Result<(), ScriptError> {
        self.check()?;
        match self.actions.len() {
            found if found == wanted => Ok(()),
            found => Err(refused(ScriptCause::Count { wanted, found })),
        }
    }
}

#[cfg(test)]
mod script_tests;
