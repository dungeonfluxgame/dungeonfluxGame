//! The parity baselines of the in-host runner (F0, `planning/in-host-runner.md` A17).
//!
//! `development/parity/<id>/` holds one baseline: its script, its tape and rolls, its canonical
//! rows and the bash revision they were recorded from. The fast tests check that every baseline is
//! there and well formed. The ignored ones play bash on a fixture host for minutes each:
//!
//! - `record_<id>` plays the script (`DF_FIXTURE_HOST=record`), writes the tape, the rolls and
//!   the rows, and notes the bash revision;
//! - `replay_<id>` plays the tape back under the same barriers and fails unless it reproduces the
//!   baseline's rows, rolls included.
//!
//! Run one at a time (`--test-threads=1 --ignored`): the host starts bash in the checkout and
//! bash's logs are in one folder. No provider is called: the host runs on its fixture backends.
#![cfg(feature = "dev-surfaces")]

#[path = "support/parity.rs"]
mod support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use df_table_host::fixture_host::explore;
use df_table_host::fixture_host::rows::{Row, canonical, compare};
use df_table_host::fixture_host::script::Script;
use df_table_host::fixture_host::{Mode, ROLLS_FILE, SCRIPT_FILE, TAPE_FILE};

use self::support::{Played, Snapshot, host_executable, play, repository, taped_answer};

/// The baselines A17 names, with the initial snapshot each starts from and the beats it plays.
const BASELINES: [(&str, &str, &str); 6] = [
    ("R1", "S0", "development/parity/explore.beats"),
    ("R2", "S0", "development/parity/explore.beats"),
    ("R3", "S0", "development/parity/explore.beats"),
    ("R4", "S0", "development/parity/explore.beats"),
    ("R5", "S0", "development/parity/explore.beats"),
    ("J3", "S0", "development/parity/explore.beats"),
];
/// The file of a baseline's canonical rows.
const ROWS_FILE: &str = "rows.json";
/// The judge kinds whose parity facts a replay must show as the baseline did: the intent judge
/// reads the line against the scene, so what it is shown decides the row.
const EQUAL_FACT_KINDS: [&str; 1] = ["player_intent"];
/// The file in a replay's work folder that lists the facts that differed for the other kinds.
const MISMATCHES_FILE: &str = "mismatches.json";
/// The file that says which bash the baseline was recorded from.
const BASH_FILE: &str = "bash.json";
/// The bash script every baseline is recorded from.
const RUNNER: &str = "development/market-thread.sh";

/// Which bash a baseline came from.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BashRevision {
    /// The commit the checkout was at.
    commit: String,
    /// Whether the working tree differed from that commit in the runner or its beats.
    dirty: bool,
    /// The SHA-256 of `market-thread.sh` as it was run.
    runner_sha256: String,
    /// The SHA-256 of the beats file as it was run.
    beats_sha256: String,
    /// The SHA-256 of the host binary the baseline was recorded on.
    host_sha256: String,
}

fn parity_directory() -> PathBuf {
    repository().join("development/parity")
}

fn snapshot_of(id: &str) -> Snapshot {
    let text = std::fs::read_to_string(parity_directory().join(format!("{id}.json")))
        .unwrap_or_else(|error| panic!("snapshot {id}: {error}"));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("snapshot {id}: {error}"))
}

fn work_directory(id: &str, mode: Mode) -> PathBuf {
    repository()
        .join("artifacts/tmp/prod/runner-F0")
        .join(format!("{id}-{}", mode.key()))
}

fn sha256_of(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(path).unwrap_or_default();
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn git(arguments: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(arguments)
        .current_dir(repository())
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
    output.unwrap_or_default()
}

fn bash_revision(beats: &Path) -> BashRevision {
    let changed = git(&[
        "status",
        "--porcelain",
        "--",
        RUNNER,
        &beats.display().to_string(),
    ]);
    BashRevision {
        commit: git(&["rev-parse", "HEAD"]),
        dirty: !changed.is_empty(),
        runner_sha256: sha256_of(&repository().join(RUNNER)),
        beats_sha256: sha256_of(beats),
        host_sha256: sha256_of(&host_executable()),
    }
}

fn write_json<T: Serialize>(path: &Path, value: &T) {
    let mut text = serde_json::to_string_pretty(value).expect("serializes");
    text.push('\n');
    std::fs::write(path, text).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
}

fn read_rows(directory: &Path) -> Vec<Row> {
    let text = std::fs::read_to_string(directory.join(ROWS_FILE))
        .unwrap_or_else(|error| panic!("rows: {error}"));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("rows: {error}"))
}

/// A run's rows with the intent each action's judge answered, in canonical form.
fn canonical_rows(played: &Played) -> Vec<Row> {
    let mut rows = played.rows.clone();
    for row in &mut rows {
        row.intent = taped_answer(&played.fixture_directory, row.n, "player_intent");
    }
    let mut known: BTreeSet<String> = played.known.clone();
    for row in &rows {
        if let Some(target) = row.intent.get("target").and_then(Value::as_str) {
            known.insert(target.to_owned());
        }
    }
    canonical(&rows, &known)
}

async fn record(id: &str) {
    let (_, snapshot_id, beats) = *BASELINES
        .iter()
        .find(|(known, _, _)| *known == id)
        .expect("a baseline");
    let mut snapshot = snapshot_of(snapshot_id);
    let baseline = parity_directory().join(id);
    let beats = repository().join(beats);
    let played = play(
        &baseline,
        &snapshot,
        &beats,
        &work_directory(id, Mode::Record),
        Mode::Record,
    )
    .await
    .unwrap_or_else(|error| panic!("{id}: {error}"));
    if snapshot.picks.is_empty() {
        snapshot.picks = played.picks.clone();
        write_json(
            &parity_directory().join(format!("{snapshot_id}.json")),
            &snapshot,
        );
    }
    for name in [TAPE_FILE, ROLLS_FILE] {
        std::fs::copy(played.fixture_directory.join(name), baseline.join(name))
            .unwrap_or_else(|error| panic!("{name}: {error}"));
    }
    write_json(&baseline.join(ROWS_FILE), &canonical_rows(&played));
    write_json(&baseline.join(BASH_FILE), &bash_revision(&beats));
}

async fn replay(id: &str) {
    let (_, snapshot_id, beats) = *BASELINES
        .iter()
        .find(|(known, _, _)| *known == id)
        .expect("a baseline");
    let baseline = parity_directory().join(id);
    let script: Script = serde_json::from_str(
        &std::fs::read_to_string(baseline.join(SCRIPT_FILE)).expect("the script"),
    )
    .expect("a script");
    let played = play(
        &baseline,
        &snapshot_of(snapshot_id),
        &repository().join(beats),
        &work_directory(id, Mode::Replay),
        Mode::Replay,
    )
    .await
    .unwrap_or_else(|error| panic!("{id}: {error}"));
    let expected = read_rows(&baseline);
    let actual = canonical_rows(&played);
    assert_eq!(expected.len(), actual.len(), "{id}: the rows");
    let mut failing = Vec::new();
    for ((wanted, found), action) in expected.iter().zip(&actual).zip(&script.actions) {
        failing.extend(
            compare(wanted, found, action.disposition, &action.ads)
                .into_iter()
                .filter(|difference| difference.fails),
        );
    }
    assert!(failing.is_empty(), "{id}: rows differ: {failing:#?}");
    let report = &played.report;
    assert!(
        report.misses.is_empty(),
        "{id}: tape misses {:?}",
        report.misses
    );
    // The parity subset of a call's facts is compared and reported; it fails a replay only for the
    // judge whose reading decides the action (A17): what a model is shown to write a reply may
    // differ with timing (what the frame watch had shown by then) without changing a row.
    let (decisive, reported): (Vec<_>, Vec<_>) = report
        .mismatches
        .iter()
        .partition(|mismatch| EQUAL_FACT_KINDS.contains(&mismatch.key.kind.as_str()));
    write_json(
        &work_directory(id, Mode::Replay).join(MISMATCHES_FILE),
        &reported,
    );
    assert!(decisive.is_empty(), "{id}: facts differ {decisive:?}");
    assert!(
        report.missed_rolls.is_empty(),
        "{id}: rolls never drawn {:?}",
        report.missed_rolls
    );
}

#[test]
fn every_baseline_a17_names_is_recorded_whole_and_its_script_obeys_the_dispositions() {
    for (id, snapshot, beats) in BASELINES {
        let directory = parity_directory().join(id);
        for name in [SCRIPT_FILE, TAPE_FILE, ROLLS_FILE, ROWS_FILE, BASH_FILE] {
            assert!(directory.join(name).is_file(), "{id}: {name} is missing");
        }
        assert!(
            parity_directory()
                .join(format!("{snapshot}.json"))
                .is_file()
        );
        assert!(repository().join(beats).is_file());
        let script: Script = serde_json::from_str(
            &std::fs::read_to_string(directory.join(SCRIPT_FILE)).expect("the script"),
        )
        .unwrap_or_else(|error| panic!("{id}: {error}"));
        script
            .check()
            .unwrap_or_else(|error| panic!("{id}: {error}"));
        if id == "J3" {
            script
                .check_count(df_table_host::fixture_host::limits::SEEDED_ACTIONS)
                .unwrap_or_else(|error| panic!("{id}: {error}"));
        }
        assert_eq!(
            read_rows(&directory).len(),
            script.actions.len(),
            "{id}: rows"
        );
    }
}

#[test]
fn the_committed_scripts_are_what_the_generator_writes() {
    for script in explore::scripts() {
        let path = parity_directory().join(&script.id).join(SCRIPT_FILE);
        let committed: Script = serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display())),
        )
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        assert_eq!(committed, script, "{}: run write_scripts", script.id);
    }
}

#[test]
#[ignore = "writes development/parity/<id>/script.json from the generator"]
fn write_scripts() {
    for script in explore::scripts() {
        let directory = parity_directory().join(&script.id);
        std::fs::create_dir_all(&directory).expect("a directory");
        write_json(&directory.join(SCRIPT_FILE), &script);
    }
}
macro_rules! baseline_tests {
    ($($record:ident, $replay:ident: $id:literal;)*) => {$(
        #[tokio::test(flavor = "multi_thread")]
        #[ignore = "plays bash on a fixture host for minutes; writes the baseline"]
        async fn $record() {
            record($id).await;
        }

        #[tokio::test(flavor = "multi_thread")]
        #[ignore = "plays bash on a fixture host for minutes"]
        async fn $replay() {
            replay($id).await;
        }
    )*};
}

baseline_tests! {
    record_r1, replay_r1: "R1";
    record_r2, replay_r2: "R2";
    record_r3, replay_r3: "R3";
    record_r4, replay_r4: "R4";
    record_r5, replay_r5: "R5";
    record_j3, replay_j3: "J3";
}
