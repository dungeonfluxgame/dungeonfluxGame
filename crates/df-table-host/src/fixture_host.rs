//! The fixture host (runner slice F0, `planning/in-host-runner.md` A17): the host answering every
//! provider from a fixture, so bash plays against it with no paid call, and the baselines of
//! `development/parity/` are recorded and replayed.
//!
//! One process is one fixture host, chosen by `DF_FIXTURE_HOST` (`record` or `replay`) with the
//! baseline's directory in `DF_FIXTURE_DIR`. It is installed once at start ([`install`]) and every
//! seam below reaches it through [`installed`]:
//!
//! - **Judges.** `DF_TEXT_BACKEND=fixture` makes the text backend [`judge::FixtureJudge`]. A call
//!   is keyed `(row, judge kind, occurrence in the row)`: the row is the action whose input the
//!   harness released last (0 before the first), the kind the request's output name, the
//!   occurrence its place among that row's calls of the kind. In record mode the answer is the
//!   baseline script's (`script::Action::judges`, else a value that fits the schema, [`fill`]) and
//!   the call is appended to the tape with the parity subset of its facts; in replay mode the
//!   answer is the tape's. An answer may point into its call's facts (`{"$fact": "<pointer>"}`),
//!   so the tape holds one answer when the ids of two runs differ. A kind the host asks from a
//!   background task ([`tape::UNTAPED_KINDS`]) is answered by the fixture alone, and one whose
//!   asks come in either order ([`derive::DERIVED_KINDS`]) from its own facts, both outside the
//!   tape.
//! - **Scans.** `DF_SCAN_BACKEND=fixture` finds as many people in a picture as the script's `scan`
//!   answer says ([`FixtureHost::scan_regions`], [`scan::masks_of`]).
//! - **Barriers.** [`barrier::Barrier`] events are noted where the table asks a seat, takes its
//!   line, gives it a notice and shows a backdrop. Both runners go through those seams, so a
//!   phone input is released only at its barrier ([`FixtureHost::wait_for`]).
//! - **Dice.** [`dice::FixtureEntropy`] is the check kit's entropy source in fixture mode: it
//!   draws from a seeded generator and notes every number against its row (record) or hands the
//!   noted number back (replay), so a roll and what follows from it reproduce.
//! - **Pictures.** [`image::FixtureImages`] is the picture backend: a plate-sized PNG, no call.
//!
//! The rows a baseline holds, their canonical form, the paired disposition of each action and the
//! scripts of the explore baselines (the seeded hundred of J3 among them) are in [`rows`],
//! [`script`] and [`explore`]; the dev routes the harness reads the host through are in
//! [`routes`].
//!
//! Nothing here exists in a production build: the module is `dev-surfaces` only, and the shipped
//! host reads none of the variables.

pub mod barrier;
pub mod derive;
pub mod dice;
pub mod explore;
pub mod fill;
pub mod image;
pub mod judge;
pub mod limits;
pub mod request;
pub mod routes;
pub mod rows;
pub mod scan;
pub mod script;
pub mod tape;

use std::collections::BTreeMap;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Notify;

use self::barrier::{Barrier, BarrierEvent};
use self::limits::MAXIMUM_BARRIER_EVENTS;
use self::request::{FixtureReport, Mismatch, RollNote};
use self::script::Script;
use self::tape::{TapeEntry, TapeKey};
use crate::environment;

/// The environment variable that turns the fixture host on: `record` or `replay`.
pub const MODE_VARIABLE: &str = "DF_FIXTURE_HOST";
/// The environment variable that names the baseline's directory: `script.json`, `tape.jsonl` and
/// `rolls.jsonl`.
pub const DIRECTORY_VARIABLE: &str = "DF_FIXTURE_DIR";
/// The value of `DF_TEXT_BACKEND` and `DF_IMAGERY_BACKEND` that selects the fixture's backend.
pub const BACKEND_NAME: &str = "fixture";
/// The script file of a baseline, inside the directory.
pub const SCRIPT_FILE: &str = "script.json";
/// The tape of a baseline: one call per line.
pub const TAPE_FILE: &str = "tape.jsonl";
/// The rolls of a baseline: one drawn number per line.
pub const ROLLS_FILE: &str = "rolls.jsonl";
/// What each call of a run was asked, whole: evidence for whoever reads a run, never compared.
pub const CALLS_FILE: &str = "calls.jsonl";

/// Whether the host writes the baseline or plays it back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Record,
    Replay,
}

impl Mode {
    pub const ALL: [Self; 2] = [Self::Record, Self::Replay];

    pub fn key(self) -> &'static str {
        match self {
            Self::Record => "record",
            Self::Replay => "replay",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == key)
    }
}

/// Why the fixture host could not be set up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixtureError {
    pub cause: FixtureCause,
}

/// The closed reasons of a [`FixtureError`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixtureCause {
    /// `DF_FIXTURE_HOST` names neither `record` nor `replay`.
    UnknownMode,
    /// The mode is set and `DF_FIXTURE_DIR` is not.
    NoDirectory,
    /// A baseline file could not be read or written.
    Unreadable { file: &'static str },
    /// A baseline file is not what it must be.
    Malformed { file: &'static str },
}

impl fmt::Display for FixtureError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.cause {
            FixtureCause::UnknownMode => {
                write!(formatter, "{MODE_VARIABLE} must be record or replay")
            }
            FixtureCause::NoDirectory => {
                write!(formatter, "{MODE_VARIABLE} needs {DIRECTORY_VARIABLE}")
            }
            FixtureCause::Unreadable { file } => {
                write!(formatter, "the fixture host cannot read or write {file}")
            }
            FixtureCause::Malformed { file } => {
                write!(formatter, "the fixture host's {file} is malformed")
            }
        }
    }
}

impl std::error::Error for FixtureError {}

/// What the host holds between calls, behind one lock.
#[derive(Debug, Default)]
struct State {
    /// The action whose input was released last, from 1; 0 before the first.
    row: u64,
    barriers: Vec<BarrierEvent>,
    /// Calls so far of each `(row, kind)`.
    calls: BTreeMap<(u64, String), u32>,
    /// Numbers drawn so far in each row.
    draws: BTreeMap<u64, u32>,
    /// Record: the baseline's script. Replay: none.
    script: Option<Script>,
    /// Replay: the tape. Record: what was written.
    tape: BTreeMap<TapeKey, TapeEntry>,
    /// Replay: the rolls. Record: what was written.
    rolls: BTreeMap<(u64, u32), u64>,
    misses: Vec<TapeKey>,
    mismatches: Vec<Mismatch>,
    missed_rolls: Vec<(u64, u32)>,
    /// Why the baseline could not be written, each time.
    failures: Vec<String>,
    /// The faces the check kit rolled, by row, in order.
    faces: Vec<(u64, rows::Face)>,
    /// How many calls and numbers were answered.
    answered: u64,
}

/// The fixture host of this process.
pub struct FixtureHost {
    mode: Mode,
    directory: PathBuf,
    state: Mutex<State>,
    wake: Notify,
}

impl fmt::Debug for FixtureHost {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FixtureHost")
            .field("mode", &self.mode)
            .field("directory", &self.directory)
            .finish_non_exhaustive()
    }
}

static INSTALLED: OnceLock<Arc<FixtureHost>> = OnceLock::new();

/// The fixture host of this process, when it was installed.
pub fn installed() -> Option<Arc<FixtureHost>> {
    INSTALLED.get().cloned()
}

/// Installs the fixture host the environment asks for, once: none when `DF_FIXTURE_HOST` is
/// unset. The directory's files are read (replay: the tape and the rolls; record: the script) and
/// the tape and rolls of a recording start empty.
pub fn install() -> Result<Option<Arc<FixtureHost>>, FixtureError> {
    let Some(mode) = environment::text(MODE_VARIABLE) else {
        return Ok(None);
    };
    let mode = Mode::from_key(&mode).ok_or(FixtureError {
        cause: FixtureCause::UnknownMode,
    })?;
    let directory = environment::path(DIRECTORY_VARIABLE).ok_or(FixtureError {
        cause: FixtureCause::NoDirectory,
    })?;
    let host = Arc::new(FixtureHost::open(mode, directory)?);
    Ok(Some(Arc::clone(INSTALLED.get_or_init(|| host))))
}

fn unreadable(file: &'static str) -> FixtureError {
    FixtureError {
        cause: FixtureCause::Unreadable { file },
    }
}

fn malformed(file: &'static str) -> FixtureError {
    FixtureError {
        cause: FixtureCause::Malformed { file },
    }
}

/// The lines of the file `name` in `directory`, each read as a `T`.
fn read_lines<T: serde::de::DeserializeOwned>(
    directory: &Path,
    name: &'static str,
) -> Result<Vec<T>, FixtureError> {
    let text = std::fs::read_to_string(directory.join(name)).map_err(|_| unreadable(name))?;
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).map_err(|_| malformed(name)))
        .collect()
}

/// A number the check kit drew, as a baseline keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RollLine {
    row: u64,
    occurrence: u32,
    bits: u64,
}

impl FixtureHost {
    /// A fixture host over `directory`: in record mode its script is read and its tape and rolls
    /// are emptied; in replay mode its tape and rolls are read.
    pub fn open(mode: Mode, directory: PathBuf) -> Result<Self, FixtureError> {
        let mut state = State::default();
        match mode {
            Mode::Record => {
                let text = std::fs::read_to_string(directory.join(SCRIPT_FILE))
                    .map_err(|_| unreadable(SCRIPT_FILE))?;
                let script: Script =
                    serde_json::from_str(&text).map_err(|_| malformed(SCRIPT_FILE))?;
                state.script = Some(script);
                for name in [TAPE_FILE, ROLLS_FILE] {
                    std::fs::write(directory.join(name), b"").map_err(|_| unreadable(name))?;
                }
            }
            Mode::Replay => {
                for entry in read_lines::<TapeEntry>(&directory, TAPE_FILE)? {
                    state.tape.insert(entry.key(), entry);
                }
                for line in read_lines::<RollLine>(&directory, ROLLS_FILE)? {
                    state.rolls.insert((line.row, line.occurrence), line.bits);
                }
            }
        }
        Ok(Self {
            mode,
            directory,
            state: Mutex::new(state),
            wake: Notify::new(),
        })
    }

    fn locked(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The row now: the action whose input was released last, 0 before the first.
    pub fn row(&self) -> u64 {
        self.locked().row
    }

    /// Starts row `row`: the harness sets it just before it releases the row's first input, so
    /// every call until the next row is keyed to it.
    pub fn set_row(&self, row: u64) {
        self.locked().row = row;
    }

    /// Notes that `barrier` happened.
    pub fn note(&self, barrier: Barrier, at_ms: u64) {
        let line = {
            let mut state = self.locked();
            if state.barriers.len() >= MAXIMUM_BARRIER_EVENTS {
                return;
            }
            let seq = state.barriers.len() as u64 + 1;
            let row = state.row;
            let line = format!(
                "FIXTURE barrier seq={seq} row={row} barrier={}",
                barrier.key()
            );
            state.barriers.push(BarrierEvent {
                seq,
                at_ms,
                row,
                barrier,
            });
            line
        };
        audit(line);
        self.wake.notify_waiters();
    }

    /// The events after `after` (a sequence number, 0 for all).
    pub fn barriers_after(&self, after: u64) -> Vec<BarrierEvent> {
        let state = self.locked();
        let from = usize::try_from(after).unwrap_or(usize::MAX);
        state.barriers.iter().skip(from).cloned().collect()
    }

    /// The events after `after`, waiting up to `wait` for the first when there is none yet.
    pub async fn wait_for(&self, after: u64, wait: Duration) -> Vec<BarrierEvent> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let waiting = self.wake.notified();
            tokio::pin!(waiting);
            // Enabled before the check, so a note between the check and the wait is not lost.
            waiting.as_mut().enable();
            let events = self.barriers_after(after);
            if !events.is_empty() || tokio::time::Instant::now() >= deadline {
                return events;
            }
            let _ = tokio::time::timeout_at(deadline, waiting).await;
        }
    }

    /// The answer to one text call: from the script (record) or the tape (replay), or the filler's
    /// when the baseline has none (a kind outside the tape, or a call it never made). The call is
    /// keyed and counted here.
    pub(crate) fn answer(&self, kind: &str, facts: &Value, schema: &Value) -> Answer {
        let before = self.strays();
        let answer = self.decide(kind, facts, schema);
        let (row, misses, mismatches) = self.strays();
        audit(format!(
            "FIXTURE call kind={kind} row={row} outcome={}",
            answer.key()
        ));
        if (misses, mismatches) != (before.1, before.2) {
            audit(format!(
                "FIXTURE stray kind={kind} row={row} misses={misses} mismatches={mismatches}"
            ));
        }
        answer
    }

    /// The row now, and how many calls the tape has no answer for and how many it answers with other
    /// facts.
    fn strays(&self) -> (u64, usize, usize) {
        let state = self.locked();
        (state.row, state.misses.len(), state.mismatches.len())
    }

    fn decide(&self, kind: &str, facts: &Value, schema: &Value) -> Answer {
        let mut state = self.locked();
        state.answered = state.answered.saturating_add(1);
        if let Some(derived) = derive::derived(kind, facts) {
            return Answer::Said(derived);
        }
        if tape::UNTAPED_KINDS.contains(&kind) {
            return Answer::Filled(None);
        }
        let row = state.row;
        let counter = state.calls.entry((row, kind.to_owned())).or_insert(0);
        *counter += 1;
        let key = TapeKey {
            row,
            kind: kind.to_owned(),
            occurrence: *counter,
        };
        let subset = tape::parity_subset(facts);
        let call = serde_json::json!({
            "row": row,
            "kind": key.kind,
            "occurrence": key.occurrence,
            "facts": facts,
            "schema": schema,
        });
        let _ = append(&self.directory, CALLS_FILE, &call);
        match self.mode {
            Mode::Record => {
                let scripted = state
                    .script
                    .as_ref()
                    .and_then(|script| script.judged(&key.kind, row, key.occurrence));
                let Some(answer) = scripted else {
                    // A kind the script answers for this row but not this many times is a call
                    // that keeps being refused: it ends there, it is not filled without end.
                    let answers_here = state
                        .script
                        .as_ref()
                        .is_some_and(|script| script.answers(&key.kind, row));
                    return match answers_here {
                        true => Answer::Exhausted,
                        false => Answer::Filled(Some(key)),
                    };
                };
                let entry = TapeEntry {
                    row,
                    kind: key.kind.clone(),
                    occurrence: key.occurrence,
                    facts: subset,
                    answer: answer.clone(),
                };
                if let Err(cause) = append(&self.directory, TAPE_FILE, &entry) {
                    state.failures.push(cause.to_string());
                    return Answer::Failed;
                }
                state.tape.insert(key, entry);
                Answer::Said(resolve(&answer, facts))
            }
            Mode::Replay => match state.tape.get(&key).cloned() {
                Some(entry) => {
                    if entry.facts != subset {
                        state.mismatches.push(Mismatch {
                            key,
                            recorded: entry.facts.clone(),
                            now: subset,
                        });
                    }
                    Answer::Said(resolve(&entry.answer, facts))
                }
                None => {
                    let taped_here = state
                        .tape
                        .keys()
                        .any(|known| known.row == key.row && known.kind == key.kind);
                    state.misses.push(key);
                    match taped_here {
                        true => Answer::Exhausted,
                        false => Answer::Filled(None),
                    }
                }
            },
        }
    }

    /// Records the answer the filler gave to the call `key` that the script did not answer, so the
    /// tape holds every taped call and replay answers it the same way.
    pub(crate) fn keep_filled(&self, key: Option<TapeKey>, facts: &Value, answer: &Value) {
        let Some(key) = key.filter(|_| self.mode == Mode::Record) else {
            return;
        };
        let entry = TapeEntry {
            row: key.row,
            kind: key.kind.clone(),
            occurrence: key.occurrence,
            facts: tape::parity_subset(facts),
            answer: answer.clone(),
        };
        let mut state = self.locked();
        if append(&self.directory, TAPE_FILE, &entry).is_ok() {
            state.tape.insert(key, entry);
        }
    }
    /// How many people a scan of a picture finds: the script's answer for the kind `scan` (record)
    /// or the tape's (replay), one when it has none.
    pub(crate) fn scan_regions(&self) -> u32 {
        let facts = serde_json::json!({});
        let regions = match self.answer("scan", &facts, &Value::Null) {
            Answer::Said(answer) => answer["regions"].as_u64().unwrap_or(1),
            Answer::Filled(key) => {
                self.keep_filled(key, &facts, &serde_json::json!({"regions": 1}));
                1
            }
            Answer::Exhausted | Answer::Failed => 1,
        };
        u32::try_from(regions).unwrap_or(1).max(1)
    }
    /// One number of the check kit's entropy: the next of the current row. In record mode `fresh`
    /// is the number drawn and it is kept; in replay mode the kept number is returned, and a
    /// number the baseline never drew is `None`.
    pub(crate) fn draw(&self, fresh: impl FnOnce(u64, u32) -> u64) -> Option<u64> {
        let mut state = self.locked();
        let row = state.row;
        let counter = state.draws.entry(row).or_insert(0);
        *counter += 1;
        let occurrence = *counter;
        match self.mode {
            Mode::Record => {
                let bits = fresh(row, occurrence);
                let line = RollLine {
                    row,
                    occurrence,
                    bits,
                };
                append(&self.directory, ROLLS_FILE, &line).ok()?;
                state.rolls.insert((row, occurrence), bits);
                audit(format!(
                    "FIXTURE roll row={row} occurrence={occurrence} mode=record"
                ));
                Some(bits)
            }
            Mode::Replay => {
                let found = state.rolls.get(&(row, occurrence)).copied();
                audit(format!(
                    "FIXTURE roll row={row} occurrence={occurrence} mode=replay found={}",
                    found.is_some()
                ));
                if found.is_none() {
                    state.missed_rolls.push((row, occurrence));
                }
                found
            }
        }
    }

    /// What the host noted so far: the row, the barriers' count, the rolls drawn and every miss.
    pub fn report(&self) -> FixtureReport {
        let state = self.locked();
        FixtureReport {
            mode: self.mode,
            row: state.row,
            barriers: state.barriers.len() as u64,
            answered: state.answered,
            taped: state.tape.len() as u64,
            faces: state.faces.clone(),
            rolls: state
                .rolls
                .iter()
                .map(|((row, occurrence), bits)| RollNote {
                    row: *row,
                    occurrence: *occurrence,
                    bits: *bits,
                })
                .collect(),
            misses: state.misses.clone(),
            mismatches: state.mismatches.clone(),
            missed_rolls: state.missed_rolls.clone(),
            failures: state.failures.clone(),
        }
    }
}

/// `answer` with every `{"$fact": "<pointer>"}` replaced by the value at that JSON pointer of the
/// call's facts: an answer that names an id the run made (the place gone back to) says where to
/// find it, so the tape holds the same answer in every run.
fn resolve(answer: &Value, facts: &Value) -> Value {
    match answer {
        Value::Object(fields) => match (fields.len(), fields.get("$fact")) {
            (1, Some(Value::String(pointer))) => {
                facts.pointer(pointer).cloned().unwrap_or(Value::Null)
            }
            _ => Value::Object(
                fields
                    .iter()
                    .map(|(key, inner)| (key.clone(), resolve(inner, facts)))
                    .collect(),
            ),
        },
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| resolve(item, facts)).collect())
        }
        other => other.clone(),
    }
}

/// What the fixture host says to a text call.
#[derive(Debug)]
pub(crate) enum Answer {
    /// The baseline's answer.
    Said(Value),
    /// The baseline answered this kind in this row as many times as it did, and no more: the call
    /// gets no usable answer, so a refused answer is not retried without end.
    Exhausted,
    /// The baseline has none: the filler answers (and a record keeps the call key it made).
    Filled(Option<TapeKey>),
    /// The baseline could not be written (the report says why).
    Failed,
}

/// Appends `value` as one line of `name` in `directory`.
fn append<T: Serialize>(
    directory: &Path,
    name: &'static str,
    value: &T,
) -> Result<(), FixtureError> {
    let mut line = serde_json::to_string(value).map_err(|_| malformed(name))?;
    line.push('\n');
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(directory.join(name))
        .map_err(|_| unreadable(name))?;
    file.write_all(line.as_bytes())
        .map_err(|_| unreadable(name))
}

/// The wall clock in milliseconds since the Unix epoch, for a barrier's time.
pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Notes the dice a roll of the check kit drew, against the current row, at the installed fixture
/// host when there is one.
pub(crate) fn note_roll(draws: &[crate::adapters::dev_check::ReportedDraw]) {
    if let Some(host) = installed() {
        let mut state = host.locked();
        let row = state.row;
        state.faces.extend(draws.iter().map(|draw| {
            (
                row,
                rows::Face {
                    sides: draw.sides,
                    value: draw.value,
                },
            )
        }));
    }
}

/// The audit area of the fixture host's lines (FIXTURE call, FIXTURE barrier, FIXTURE roll).
const AREA: &str = "FIXTURE";

/// Records one line through the shared audit path.
fn audit(line: String) {
    df_observe::record_audit_line(AREA, line);
}

/// Notes `barrier` at the installed fixture host, when there is one. The seams call this and
/// nothing else.
pub(crate) fn note(barrier: Barrier) {
    if let Some(host) = installed() {
        host.note(barrier, now_ms());
    }
}

#[cfg(test)]
mod fixture_host_tests;

impl Answer {
    /// How the call was answered, for the audit line.
    fn key(&self) -> &'static str {
        match self {
            Self::Said(_) => "said",
            Self::Exhausted => "exhausted",
            Self::Filled(_) => "filled",
            Self::Failed => "failed",
        }
    }
}
