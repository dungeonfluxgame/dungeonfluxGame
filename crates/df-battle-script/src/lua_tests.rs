//! The Lua test runner: `cargo test -p df-battle-script lua_tests` runs every `*_test.lua` under
//! `rules/tests/` and `scripts/tests/` in `assets/battle/`, subfolders included, each file in a
//! fresh runtime on a flat grid with a fixed seed, and each test in an empty world. A file
//! registers tests with `t.test(name, function)`, returns a table of named test functions, or
//! both; returned tests run after registered ones, in name order. `t.grid{...}` at a file's top
//! level gives its tests floor heights, missing floors and walls (see `test_library.lua`).
//! `DF_BATTLE_LUA_TEST=<file>` runs one file (relative to `assets/battle/`, the repository or the
//! crate, or absolute). Add `-- --nocapture` to see the passing tests too.
use crate::{
    engine::{Engine, script_message},
    grid::FlatGrid,
    snapshot::{CONFIG_RESOURCE, PARTY_RESOURCE},
};
use mlua::{Function, LuaSerdeExt, ObjectLike, Table};
use serde::Deserialize;
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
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

struct TestOutcome {
    file: String,
    test: String,
    failure: Option<String>,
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
    let mut files: Vec<(&str, usize, usize)> = Vec::new();
    for outcome in outcomes {
        if files
            .last()
            .is_none_or(|(file, _, _)| *file != outcome.file)
        {
            files.push((&outcome.file, 0, 0));
        }
        if let Some((_, passed, failed)) = files.last_mut() {
            if outcome.failure.is_some() {
                *failed += 1;
            } else {
                *passed += 1;
            }
        }
    }
    files
        .iter()
        .map(|(file, passed, failed)| {
            let verdict = if *failed == 0 { "PASS" } else { "FAIL" };
            format!("{verdict} {file}: {passed} passed, {failed} failed")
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
    };
    let config = json!({ "seed": TEST_SEED, "level_id": "lua_test", "scene_id": "lua_test" });
    let grid = Arc::new(FlatGrid::new(TEST_GRID_SIDE, TEST_GRID_SIDE));
    let resources = vec![(CONFIG_RESOURCE, config), (PARTY_RESOURCE, json!([]))];
    let engine = match Engine::new(root, TEST_SEED, grid, resources) {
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
    let tests = match returned.and_then(|returned| {
        collect_tests(&registered, returned).map_err(|error| script_message(&error))
    }) {
        Ok(tests) => tests,
        Err(error) => return vec![outcome("(file)", Some(error))],
    };
    let mut outcomes = Vec::new();
    for (test, body) in tests {
        engine.reset_world();
        outcomes.push(outcome(&test, engine.call(&body).err()));
    }
    if outcomes.is_empty() {
        outcomes.push(outcome(
            "(file)",
            Some(format!("{name} registers no t.test")),
        ));
    }
    outcomes
}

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
    let summary = format!(
        "{}\n\n{}\nLua tests: {} passed, {failed} failed, in {} files",
        report(&outcomes),
        file_summary(&outcomes),
        outcomes.len() - failed,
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
        .filter(|outcome| outcome.failure.is_none())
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
        "PASS rules/tests/classes/fighter_test.lua: 1 passed, 0 failed"
    );
}
