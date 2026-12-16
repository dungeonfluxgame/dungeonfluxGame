//! Subprocess discovery, environment allowlist isolation, profile guard, and process-tree cleanup
//! for the scenario runner.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::Stdio;

/// Minimal parent environment variables forwarded to the dev scenario runner subprocess after
/// `env_clear()`, preventing host API keys, payment secrets, and DB URLs from leaking into the
/// bash runner.
const SCENARIO_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USERPROFILE",
    "TMPDIR",
    "TEMP",
    "TMP",
    "SYSTEMROOT",
    "COMSPEC",
    "MSYS2_ARG_CONV_EXCL",
];

fn is_scenario_allowed_env_name(name: &str) -> bool {
    SCENARIO_ENV_ALLOWLIST
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(name))
}

pub(super) fn filtered_scenario_env<I, K, V>(vars: I) -> Vec<(OsString, OsString)>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<OsString>,
    V: Into<OsString>,
{
    vars.into_iter()
        .filter_map(|(k, v)| {
            let key: OsString = k.into();
            let name = key.to_str()?;
            is_scenario_allowed_env_name(name).then(|| (key, v.into()))
        })
        .collect()
}

pub(super) fn is_non_dev_scenario_profile(
    df_env: Option<&str>,
    df_profile: Option<&str>,
) -> bool {
    let disallowed = |raw: Option<&str>| {
        raw.map(str::trim).is_some_and(|value| {
            !value.is_empty()
                && !value.eq_ignore_ascii_case("dev")
                && !value.eq_ignore_ascii_case("development")
                && !value.eq_ignore_ascii_case("local")
                && !value.eq_ignore_ascii_case("test")
        })
    };
    cfg!(not(feature = "dev-surfaces")) || disallowed(df_env) || disallowed(df_profile)
}

/// Where Git for Windows installs, when `git` does not say.
#[cfg(windows)]
const GIT_BASH: &str = r"C:\Program Files\Git\bin\bash.exe";
/// The variable that names the scenario's shell when `--scenario-shell` does not.
pub const SHELL_VARIABLE: &str = "DF_SCENARIO_SHELL";

/// No bash to run the scenario's runner was found: the paths tried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellMissing {
    pub tried: Vec<PathBuf>,
}

impl std::fmt::Display for ShellMissing {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let tried: Vec<String> = self
            .tried
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        write!(
            formatter,
            "the scenario needs Git Bash to run its runner and found none (tried: {}); install \
             Git for Windows, or name the shell with --scenario-shell <path> or {SHELL_VARIABLE}",
            tried.join(", ")
        )
    }
}

impl std::error::Error for ShellMissing {}

/// The bash that runs the runner: the one named (`--scenario-shell`, else `DF_SCENARIO_SHELL`),
/// which must exist, else Git Bash of the Git install (`git --exec-path`, then its usual place).
pub async fn find_shell(named: Option<&Path>) -> Result<PathBuf, ShellMissing> {
    let named = named
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os(SHELL_VARIABLE).map(PathBuf::from));
    let candidates = match named {
        Some(path) => vec![path],
        None => installed_shells().await,
    };
    for candidate in &candidates {
        if tokio::fs::metadata(candidate)
            .await
            .is_ok_and(|found| found.is_file())
        {
            return Ok(candidate.clone());
        }
    }
    Err(ShellMissing { tried: candidates })
}

/// Git Bash beside the Git on the PATH (`<git>/mingw64/libexec/git-core` → `<git>/bin/bash.exe`),
/// then where Git for Windows installs.
#[cfg(windows)]
async fn installed_shells() -> Vec<PathBuf> {
    let mut shells = Vec::new();
    let exec_path = tokio::process::Command::new("git")
        .arg("--exec-path")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await;
    if let Some(output) = exec_path.ok().filter(|output| output.status.success()) {
        let exec_path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
        if let Some(git) = exec_path.ancestors().nth(3) {
            shells.push(git.join("bin").join("bash.exe"));
        }
    }
    shells.push(PathBuf::from(GIT_BASH));
    shells
}

/// Elsewhere bash is where the system keeps it.
#[cfg(not(windows))]
async fn installed_shells() -> Vec<PathBuf> {
    vec![PathBuf::from("/bin/bash"), PathBuf::from("/usr/bin/bash")]
}

/// Kills the runner's process tree (its curl and CLI children too); how it went.
#[cfg(windows)]
pub(super) async fn kill_tree(pid: u32) -> &'static str {
    let killed = tokio::process::Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
    match killed {
        Ok(status) if status.success() => "killed",
        Ok(_) => "kill_refused",
        Err(_) => "kill_failed",
    }
}

/// Elsewhere only the runner is killed, when its task is dropped.
#[cfg(not(windows))]
pub(super) async fn kill_tree(_pid: u32) -> &'static str {
    "runner_only"
}
