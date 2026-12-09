//! The `df-runner` binary: the trusted per-host runner entrypoint (`deploy/images/Dockerfile`).
//! It holds no game, payment or provider credentials and takes a single `--config <path>` file.
#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::{ffi::OsString, fs, path::PathBuf, process::ExitCode};

    pub fn main() -> ExitCode {
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        let config_path = match parse_args(&args) {
            Ok(path) => path,
            Err(message) => {
                eprintln!("usage: df-runner --config <path> ({message})");
                return ExitCode::from(2);
            }
        };

        let contents = match fs::read_to_string(&config_path) {
            Ok(contents) if !contents.trim().is_empty() => contents,
            Ok(_) => {
                eprintln!("runner config is empty: {}", config_path.display());
                return ExitCode::FAILURE;
            }
            Err(error) => {
                eprintln!(
                    "runner config unreadable {}: {}",
                    config_path.display(),
                    error.kind()
                );
                return ExitCode::FAILURE;
            }
        };

        for required in ["[instance]", "[docker]", "[database]", "[slot_files]"] {
            if !contents.contains(required) {
                eprintln!(
                    "runner config {} is missing required section {required}",
                    config_path.display()
                );
                return ExitCode::FAILURE;
            }
        }

        // Fail closed until the production unix-socket Docker proxy transport adapter is wired.
        df_observe::record_audit_line(
            "RUNNER",
            format!(
                "RUNNER startup status=refused reason=docker_proxy_transport_unavailable config={}",
                config_path.display()
            ),
        );
        eprintln!(
            "docker proxy unix-socket transport unavailable; df-runner refused to start with {}",
            config_path.display()
        );
        ExitCode::FAILURE
    }

    fn parse_args(args: &[OsString]) -> Result<PathBuf, &'static str> {
        let mut iter = args.iter();
        let flag = iter.next().ok_or("missing --config")?;
        if flag.to_str() != Some("--config") {
            return Err("expected --config <path>");
        }
        let path = iter.next().ok_or("missing path after --config")?;
        if iter.next().is_some() {
            return Err("unexpected extra argument");
        }
        Ok(PathBuf::from(path))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    native::main()
}

/// The runner is native-only; the browser target builds an empty program.
#[cfg(target_arch = "wasm32")]
fn main() {}
