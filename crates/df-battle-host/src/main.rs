//! `df-battle`: the battle dev host. Reads its environment, prints its audit lines and serves.
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use df_battle_host::options::{
    ASSETS_DIRECTORY_VARIABLE, BATTLE_USAGE, EnvironmentDefaults, LEVELS_DIRECTORY_VARIABLE,
    PARTY_VARIABLE, PRODUCTION_VARIABLE, REPLAYS_DIRECTORY_VARIABLE, TICK_MS_VARIABLE, parse,
};
use df_battle_host::serve::run_serve;

/// The terminal is this host's log: each audit line is printed as it is recorded.
fn print_line(_event: &'static str, line: String) {
    // A closed terminal leaves nowhere to report the failure; the line is dropped with it.
    let _ = writeln!(std::io::stdout().lock(), "{line}");
}

fn environment_path(variable: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let defaults = EnvironmentDefaults {
        levels_directory: environment_path(LEVELS_DIRECTORY_VARIABLE),
        assets_directory: environment_path(ASSETS_DIRECTORY_VARIABLE),
        tick_ms: std::env::var(TICK_MS_VARIABLE)
            .ok()
            .filter(|value| !value.is_empty()),
        party: environment_path(PARTY_VARIABLE),
        replays_directory: environment_path(REPLAYS_DIRECTORY_VARIABLE),
        production: std::env::var(PRODUCTION_VARIABLE)
            .ok()
            .is_some_and(|value| matches!(value.trim(), "1" | "true" | "TRUE" | "yes")),
    };
    let options = match parse(&arguments, defaults) {
        Ok(options) => options,
        Err(error) => {
            let _ = writeln!(
                std::io::stderr().lock(),
                "df-battle: {error}\n{BATTLE_USAGE}"
            );
            return ExitCode::from(2);
        }
    };
    df_observe::install_audit_sink(print_line);
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = writeln!(std::io::stderr().lock(), "df-battle: no runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run_serve(options)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(std::io::stderr().lock(), "df-battle: {error}");
            ExitCode::FAILURE
        }
    }
}
