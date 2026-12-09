#![forbid(unsafe_code)]

use std::io::Write;
use std::process::ExitCode;

#[cfg(feature = "dev-surfaces")]
use df_table_host::command::usage_text;
#[cfg(feature = "dev-surfaces")]
use df_table_host::dev::run_dev;
#[cfg(feature = "dev-surfaces")]
use df_table_host::options::{PORT_VARIABLE, parse_dev_arguments};
use df_table_host::options::{SERVE_USAGE, parse_serve_options};
#[cfg(feature = "dev-surfaces")]
use df_table_host::repl::run_repl;
use df_table_host::serve::{run_placed, run_serve, write_terminal_line};

fn fail(text: &str) -> ExitCode {
    // A closed stderr leaves nothing else to report to.
    let _ = writeln!(std::io::stderr().lock(), "{text}");
    ExitCode::FAILURE
}

#[tokio::main]
async fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.split_first() {
        Some((mode, rest)) if mode == "serve" => {
            let options = match parse_serve_options(rest) {
                Ok(options) => options,
                Err(error) => return fail(&error.to_string()),
            };
            // A development host reads the SRD content from the path the environment names; the
            // production host installs the content its release package carries.
            #[cfg(feature = "dev-surfaces")]
            if let Err(error) = df_table_host::creation::srd::install_srd_from_environment() {
                return fail(&error.to_string());
            }
            // A placed start reads its descriptor from stdin; nothing else carries a key.
            let placed = options.placement.is_some();
            let served = if placed {
                run_placed(options, write_terminal_line).await
            } else {
                run_serve(options, write_terminal_line).await
            };
            match served {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    let code = error.exit_code();
                    fail(&error.to_string());
                    // A placed start that failed leaves at once: its read of stdin cannot be
                    // cancelled, and the runtime would wait for it, past the frame's deadline.
                    if placed {
                        std::process::exit(i32::from(code));
                    }
                    ExitCode::from(code)
                }
            }
        }
        // The placer asks which build this is before it places a table on it.
        Some((mode, rest)) if mode == "build-profile" && rest.is_empty() => {
            write_terminal_line(df_table_host::BUILD_PROFILE);
            ExitCode::SUCCESS
        }
        // The release build asks the host's own verifier before it promotes a package.
        #[cfg(not(feature = "dev-surfaces"))]
        Some((mode, rest)) if mode == "check-package" => match rest {
            [directory] => {
                match df_table_host::playground::package::load_version(std::path::Path::new(
                    directory,
                )) {
                    Ok(package) => {
                        write_terminal_line(&format!("package ok: revision {}", package.revision));
                        ExitCode::SUCCESS
                    }
                    Err(error) => fail(&error.to_string()),
                }
            }
            _ => fail("df-table check-package DIRECTORY"),
        },
        #[cfg(feature = "dev-surfaces")]
        Some((mode, rest)) if mode == "dev" => {
            let environment_port = df_table_host::environment::text(PORT_VARIABLE);
            let (port, words) = match parse_dev_arguments(rest, environment_port.as_deref()) {
                Ok(parsed) => parsed,
                Err(error) => return fail(&error.to_string()),
            };
            if words == ["repl"] {
                return match run_repl(port, std::io::BufReader::new(std::io::stdin())).await {
                    0 => ExitCode::SUCCESS,
                    _ => ExitCode::FAILURE,
                };
            }
            match run_dev(port, &words).await {
                Ok(text) => {
                    write_terminal_line(&text);
                    ExitCode::SUCCESS
                }
                Err(error) => fail(&error.to_string()),
            }
        }
        #[cfg(feature = "dev-surfaces")]
        _ => fail(&format!(
            "df-table serve ...  or  df-table dev ...\n\n{SERVE_USAGE}\n\n{}",
            usage_text()
        )),
        #[cfg(not(feature = "dev-surfaces"))]
        _ => fail(&format!("df-table serve ...\n\n{SERVE_USAGE}")),
    }
}
