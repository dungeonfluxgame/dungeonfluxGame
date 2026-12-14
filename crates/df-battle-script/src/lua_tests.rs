//! The Lua test runner: `cargo test -p df-battle-script lua_tests` runs every `*_test.lua` under
//! `rules/tests/` and `scripts/tests/` in `assets/battle/`, subfolders included, each file in a
//! fresh runtime on a flat grid with a fixed seed, and each test in an empty world. A file
//! registers tests with `t.test(name, function)`, returns a table of named test functions, or
//! both; returned tests run after registered ones, in name order. `t.grid{...}` at a file's top
//! level gives its tests floor heights, missing floors and walls, and `t.motions{...}` the shipped
//! motion database with the weapon classes it names (see `test_library.lua`).
//! `DF_BATTLE_LUA_TEST=<file>` runs one file (relative to `assets/battle/`, the repository or the
//! crate, or absolute). Add `-- --nocapture` to see the passing tests too.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use mlua::{Function, LuaSerdeExt, ObjectLike, Table};
use serde::Deserialize;
use serde_json::json;

use df_rig::WeaponClass;

use crate::{
    engine::{Engine, script_message},
    grid::FlatGrid,
    motion::{BattleMotions, TableWeapons},
    snapshot::{CONFIG_RESOURCE, PARTY_RESOURCE},
};

const TEST_LIBRARY: &str = include_str!("test_library.lua");
const TEST_FOLDERS: [&str; 2] = ["rules/tests", "scripts/tests"];
const TEST_FILE_SUFFIX: &str = "_test.lua";
const TEST_SEED: u64 = 1;
const TEST_GRID_SIDE: u16 = 20;
const ONE_FILE_VARIABLE: &str = "DF_BATTLE_LUA_TEST";

/// What `t.grid{...}` asks for.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GridSpec {
    #[serde(default = "default_side")]
    cols: u16,
    #[serde(default = "default_side")]
    rows: u16,
    #[serde(default)]
    heights: Vec<(u16, u16, f32)>,
    #[serde(default)]
    no_floor: Vec<(u16, u16)>,
    #[serde(default)]
    walls: Vec<(u16, u16, u16, u16)>,
}

fn default_side() -> u16 {
    TEST_GRID_SIDE
}

impl GridSpec {
    fn build(self) -> FlatGrid {
        let mut grid = FlatGrid::new(self.cols, self.rows);
        for (col, row, height_m) in self.heights {
            grid = grid.with_height(col, row, height_m);
        }
        for (col, row) in self.no_floor {
            grid = grid.without_floor(col, row);
        }
        for (from_col, from_row, to_col, to_row) in self.walls {
            grid = grid.with_wall((from_col, from_row), (to_col, to_row));
        }
        grid
    }
}

/// The file's `t.grid` request, when it made one.
fn requested_grid(registered: &Table) -> Result<Option<FlatGrid>, String> {
    let spec: mlua::Value = registered
        .get("grid")
        .map_err(|error| script_message(&error))?;
    if spec.is_nil() {
        return Ok(None);
    }
    let lua = registered.weak_lua().upgrade();
    let spec: GridSpec = lua
        .from_value(spec)
        .map_err(|error| format!("t.grid: {}", script_message(&error)))?;
    Ok(Some(spec.build()))
}

/// The shipped motion database, found through the models manifest's `motions.index` and loaded
/// once for every file that asks for it.
fn shipped_motions() -> Result<BattleMotions, String> {
    static DATABASE: OnceLock<Result<BattleMotions, String>> = OnceLock::new();
    DATABASE
        .get_or_init(|| {
            let models = battle_root().join("models");
            let manifest = std::fs::read(models.join("manifest.json"))
                .map_err(|error| format!("the models manifest: {error}"))?;
            let manifest: serde_json::Value = serde_json::from_slice(&manifest)
                .map_err(|error| format!("the models manifest: {error}"))?;
            let index = manifest["motions"]["index"]
                .as_str()
                .ok_or("the models manifest names no motions.index")?;
            BattleMotions::load(&models.join(index), Arc::new(TableWeapons::default()))
                .map_err(|error| error.to_string())
        })
        .clone()
}

/// The file's `t.motions` request, when it made one: the shipped database with its weapons.
fn requested_motions(registered: &Table) -> Result<Option<BattleMotions>, String> {
    let spec: mlua::Value = registered
        .get("motions")
        .map_err(|error| script_message(&error))?;
    if spec.is_nil() {
        return Ok(None);
    }
    let lua = registered.weak_lua().upgrade();
    let classes: BTreeMap<String, WeaponClass> = lua
        .from_value(spec)
        .map_err(|error| format!("t.motions: {}", script_message(&error)))?;
    let weapons = Arc::new(TableWeapons::new(classes));
    Ok(Some(shipped_motions()?.with_weapons(weapons)))
}

struct TestOutcome {
    file: String,
    test: String,
    failure: Option<String>,
    /// Passed without a check but printed PENDING (or is named PENDING): waits on a missing piece.
    pending: bool,
}

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn battle_root() -> PathBuf {
    crate_root().join("../../assets/battle")
}

/// Every test file under the test folders and their subfolders, in name order, as (path, name
/// relative to the root). Other files there are helpers and are not run.
fn discover_test_files(root: &Path) -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    for folder in TEST_FOLDERS {
        collect_test_files(&root.join(folder), folder, &mut files);
    }
    files.sort_by(|left, right| left.1.cmp(&right.1));
    files
}

/// A folder that cannot be read (not created yet) holds no tests.
fn collect_test_files(directory: &Path, relative: &str, files: &mut Vec<(PathBuf, String)>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let relative_name = format!("{relative}/{name}");
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            collect_test_files(&entry.path(), &relative_name, files);
        } else if name.ends_with(TEST_FILE_SUFFIX) {
            files.push((entry.path(), relative_name));
        }
    }
}

/// One line per file: its passed and failed counts.
fn file_summary(outcomes: &[TestOutcome]) -> String {
    let mut files: Vec<(&str, usize, usize, usize)> = Vec::new();
    for outcome in outcomes {
        if files
            .last()
            .is_none_or(|(file, _, _, _)| *file != outcome.file)
        {
            files.push((&outcome.file, 0, 0, 0));
        }
        if let Some((_, passed, failed, pending)) = files.last_mut() {
            if outcome.failure.is_some() {
                *failed += 1;
            } else if outcome.pending {
                *pending += 1;
            } else {
                *passed += 1;
            }
        }
    }
    files
        .iter()
        .map(|(file, passed, failed, pending)| {
            let verdict = if *failed == 0 { "PASS" } else { "FAIL" };
            format!("{verdict} {file}: {passed} passed, {failed} failed, {pending} pending")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn resolve_one_file(root: &Path, requested: &str) -> (PathBuf, String) {
    let candidates = [
        PathBuf::from(requested),
        root.join(requested),
        crate_root().join("../..").join(requested),
        crate_root().join(requested),
    ];
    let Some(path) = candidates
        .iter()
        .find_map(|candidate| candidate.canonicalize().ok())
    else {
        panic!(
            "{ONE_FILE_VARIABLE}={requested}: no such file under assets/battle, the repository \
             or the crate"
        );
    };
    let name = root
        .canonicalize()
        .ok()
        .and_then(|root| path.strip_prefix(root).ok().map(Path::to_path_buf))
        .unwrap_or_else(|| path.clone())
        .to_string_lossy()
        .replace('\\', "/");
    (path, name)
}

fn run_test_file(root: &Path, path: &Path, name: &str) -> Vec<TestOutcome> {
    let outcome = |test: &str, failure: Option<String>| TestOutcome {
        file: name.to_owned(),
        test: test.to_owned(),
        failure,
        pending: false,
    };
    let config = json!({ "seed": TEST_SEED, "level_id": "lua_test", "scene_id": "lua_test" });
    let grid = Arc::new(FlatGrid::new(TEST_GRID_SIDE, TEST_GRID_SIDE));
    let resources = vec![(CONFIG_RESOURCE, config), (PARTY_RESOURCE, json!([]))];
    let engine = match Engine::new(root, TEST_SEED, grid, resources, None) {
        Ok(engine) => engine,
        Err(error) => return vec![outcome("(runtime)", Some(error))],
    };
    let registered: Table = match engine.run_file("battle_test_library", TEST_LIBRARY) {
        Ok(registered) => registered,
        Err(error) => return vec![outcome("(test library)", Some(error))],
    };
    let returned = std::fs::read_to_string(path)
        .map_err(|error| format!("{name}: could not be read: {error}"))
        .and_then(|source| engine.run_file::<mlua::Value>(name, &source));
    match requested_grid(&registered) {
        Ok(Some(grid)) => engine.replace_grid(Arc::new(grid)),
        Ok(None) => {}
        Err(error) => return vec![outcome("(t.grid)", Some(error))],
    }
    match requested_motions(&registered) {
        Ok(Some(motions)) => engine.replace_motions(motions),
        Ok(None) => {}
        Err(error) => return vec![outcome("(t.motions)", Some(error))],
    }
    let tests = match returned.and_then(|returned| {
        collect_tests(&registered, returned).map_err(|error| script_message(&error))
    }) {
        Ok(tests) => tests,
        Err(error) => return vec![outcome("(file)", Some(error))],
    };
    let mut outcomes = Vec::new();
    for (test, body) in tests {
        engine.reset_world();
        outcomes.push(run_one_test(&engine, &registered, &test, &body, name));
    }
    if outcomes.is_empty() {
        outcomes.push(outcome(
            "(file)",
            Some(format!("{name} registers no t.test")),
        ));
    }
    outcomes
}

/// Runs one test and classifies it: a failure, a pass with at least one check, a pending test
/// (no check, but it printed or is named PENDING), or a failure for a test that made no check.
fn run_one_test(
    engine: &Engine,
    registered: &Table,
    test: &str,
    body: &Function,
    file: &str,
) -> TestOutcome {
    let mut outcome = TestOutcome {
        file: file.to_owned(),
        test: test.to_owned(),
        failure: None,
        pending: false,
    };
    let begin = registered
        .get::<Function>("begin")
        .and_then(|begin| begin.call::<()>(test));
    if let Err(error) = begin {
        outcome.failure = Some(script_message(&error));
        return outcome;
    }
    if let Err(error) = engine.call(body) {
        outcome.failure = Some(error);
        return outcome;
    }
    match registered
        .get::<Function>("verdict")
        .and_then(|verdict| verdict.call::<String>(()))
    {
        Ok(verdict) if verdict == "checked" => {}
        Ok(verdict) if verdict == "pending" => outcome.pending = true,
        Ok(_) => {
            outcome.failure = Some(NO_CHECK.to_owned());
        }
        Err(error) => outcome.failure = Some(script_message(&error)),
    }
    outcome
}

/// The failure of a test that made no check and printed no PENDING line.
const NO_CHECK: &str = concat!(
    "the test made no check (t.eq, t.ok, t.fails, assert) ",
    "and printed no PENDING, so it cannot fail",
);

/// The `t.test` registrations in order, then the returned table's functions in name order.
fn collect_tests(
    registered: &Table,
    returned: mlua::Value,
) -> mlua::Result<Vec<(String, Function)>> {
    let mut tests = Vec::new();
    for entry in registered.sequence_values::<Table>() {
        let entry = entry?;
        tests.push((entry.get::<String>("name")?, entry.get::<Function>("body")?));
    }
    if let mlua::Value::Table(table) = returned {
        let mut named = Vec::new();
        for pair in table.pairs::<String, Function>() {
            named.push(pair?);
        }
        named.sort_by(|left, right| left.0.cmp(&right.0));
        tests.extend(named);
    }
    Ok(tests)
}

fn report(outcomes: &[TestOutcome]) -> String {
    let mut lines = Vec::new();
    for outcome in outcomes {
        match &outcome.failure {
            None if outcome.pending => {
                lines.push(format!("PEND {} > {}", outcome.file, outcome.test));
            }
            None => lines.push(format!("ok   {} > {}", outcome.file, outcome.test)),
            Some(failure) => {
                lines.push(format!("FAIL {} > {}", outcome.file, outcome.test));
                lines.extend(failure.lines().map(|line| format!("       {line}")));
            }
        }
    }
    lines.join("\n")
}

#[test]
fn lua_tests() {
    let root = battle_root();
    let files = match std::env::var(ONE_FILE_VARIABLE) {
        Ok(requested) => vec![resolve_one_file(&root, &requested)],
        Err(_) => discover_test_files(&root),
    };
    if files.is_empty() {
        println!("no Lua tests under {}", root.display());
        return;
    }
    let outcomes: Vec<TestOutcome> = files
        .iter()
        .flat_map(|(path, name)| run_test_file(&root, path, name))
        .collect();
    let failed = outcomes
        .iter()
        .filter(|outcome| outcome.failure.is_some())
        .count();
    let pending = outcomes
        .iter()
        .filter(|outcome| outcome.failure.is_none() && outcome.pending)
        .count();
    let summary = format!(
        "{}\n\n{}\nLua tests: {} passed, {failed} failed, {pending} pending, in {} files",
        report(&outcomes),
        file_summary(&outcomes),
        outcomes.len() - failed - pending,
        files.len()
    );
    println!("{summary}");
    assert_eq!(failed, 0, "\n{summary}");
}

#[test]
fn the_runner_names_each_test_and_gives_the_file_and_line_of_a_failure() {
    let root = crate_root().join("tests/fixtures");
    let name = "rules/tests/sample_test.lua";

    let outcomes = run_test_file(&root, &root.join(name), name);

    let passed: Vec<&str> = outcomes
        .iter()
        .filter(|outcome| outcome.failure.is_none() && !outcome.pending)
        .map(|outcome| outcome.test.as_str())
        .collect();
    assert_eq!(
        passed,
        [
            "rolls are seeded",
            "rules load through require",
            "each test starts empty",
            "returned_tests_run_too"
        ]
    );
    let failure = outcomes
        .iter()
        .find(|outcome| outcome.test == "a wrong total fails")
        .unwrap();
    let message = failure.failure.as_deref().unwrap();
    assert!(
        message.starts_with("rules/tests/sample_test.lua:27: expected 5, got 4"),
        "{message}"
    );
    let by_name = |name: &str| {
        outcomes
            .iter()
            .find(|outcome| outcome.test == name)
            .unwrap()
    };
    assert_eq!(
        by_name("a test with no check fails").failure.as_deref(),
        Some(NO_CHECK)
    );
    let pending = by_name("a test that prints PENDING waits");
    assert!(pending.failure.is_none() && pending.pending);
}

#[test]
fn a_test_file_gets_the_heights_missing_floors_and_walls_it_asks_for_with_t_grid() {
    let root = crate_root().join("tests/fixtures");
    let name = "rules/tests/grid_test.lua";

    let outcomes = run_test_file(&root, &root.join(name), name);

    assert_eq!(
        report(&outcomes).matches("ok   ").count(),
        3,
        "{}",
        report(&outcomes)
    );
}

#[test]
fn test_files_are_found_in_subfolders_and_helpers_beside_them_are_skipped() {
    let root = crate_root().join("tests/fixtures");

    let names: Vec<String> = discover_test_files(&root)
        .into_iter()
        .map(|(_, name)| name)
        .collect();

    assert_eq!(
        names,
        [
            "rules/tests/classes/fighter_test.lua",
            "rules/tests/grid_test.lua",
            "rules/tests/sample_test.lua",
        ]
    );
    let nested = run_test_file(&root, &root.join(&names[0]), &names[0]);
    assert_eq!(
        file_summary(&nested),
        "PASS rules/tests/classes/fighter_test.lua: 1 passed, 0 failed, 0 pending"
    );
}
