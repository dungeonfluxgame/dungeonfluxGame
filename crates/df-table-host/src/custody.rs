//! The custody start check (`planning/hosted-placement.md` 5.1): a placed host receives provider
//! keys on its stdin, so it starts only on a machine that cannot write them to disk by swap or
//! by a crash dump. It fails closed: a fact that cannot be read is a refusal.
//!
//! What it checks, as typed facts read from the files the kernel and systemd publish:
//! no active swap (`/proc/swaps`), `core_pattern` exactly `|/bin/false`, a core size limit of
//! zero (`/proc/self/limits`, the unit's `LimitCORE=0`), and `Storage=none` and
//! `ProcessSizeMax=0` in `coredump.conf` (a drop-in overrides the file; the last assignment
//! wins). The paths are a value ([`CustodyPaths`]), so tests read fixtures. A relaxed mode
//! ([`CustodyMode::Preview`], the local-development run) skips the reads and says so; it is
//! chosen by an argument that the options accept only for a loopback `--bind`.
//!
//! The refusal is not one of the ten `StartExit` codes (T0 froze them): it exits with a
//! non-typed code, which the supervisor reads as an early exit, and the cause rides in the
//! host's last line and in the telemetry record. A distinct code is a coordinated T0 change.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// The `core_pattern` that discards every dump.
pub const DISCARD_CORE_PATTERN: &str = "|/bin/false";

/// Whether the checks are enforced or relaxed for a local run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CustodyMode {
    /// Every fact must be as required.
    Enforced,
    /// No fact is read; the host is loopback-only and says the checks are relaxed.
    Preview,
}

/// What the check found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CustodyOutcome {
    /// Every fact was read and as required.
    Verified,
    /// The checks were not made (preview).
    Relaxed,
}

impl CustodyOutcome {
    /// The word the audit line carries.
    pub fn key(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Relaxed => "relaxed",
        }
    }
}

/// The fact that failed, whether it was wrong or could not be read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CustodyCause {
    /// A swap area is active, or the list could not be read.
    Swap,
    /// `core_pattern` is not `|/bin/false`, or could not be read.
    CorePattern,
    /// The core size limit is not zero, or could not be read.
    CoreLimit,
    /// `coredump.conf` does not say `Storage=none`.
    CoredumpStorage,
    /// `coredump.conf` does not say `ProcessSizeMax=0`.
    CoredumpProcessSize,
}

impl CustodyCause {
    /// The word the audit line and the report carry.
    pub fn key(self) -> &'static str {
        match self {
            Self::Swap => "swap",
            Self::CorePattern => "core_pattern",
            Self::CoreLimit => "core_limit",
            Self::CoredumpStorage => "coredump_storage",
            Self::CoredumpProcessSize => "coredump_process_size",
        }
    }
}

/// A refused custody check. Carries the failed fact's name and never a value read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CustodyRefusal {
    /// The first fact that failed.
    pub cause: CustodyCause,
}

impl fmt::Display for CustodyRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "this machine cannot keep provider keys out of storage ({})",
            self.cause.key()
        )
    }
}

impl std::error::Error for CustodyRefusal {}

/// The files the facts are read from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CustodyPaths {
    /// `/proc/swaps`.
    pub swaps: PathBuf,
    /// `/proc/sys/kernel/core_pattern`.
    pub core_pattern: PathBuf,
    /// `/proc/self/limits`.
    pub limits: PathBuf,
    /// `/etc/systemd/coredump.conf`.
    pub coredump_conf: PathBuf,
    /// `/etc/systemd/coredump.conf.d`, whose `*.conf` files override the main file in name order.
    pub coredump_drop_ins: PathBuf,
}

impl CustodyPaths {
    /// The paths of a fixture directory: the file names the facts are read from, directly under
    /// `root` (a test writes them there).
    pub fn under(root: &Path) -> Self {
        Self {
            swaps: root.join("swaps"),
            core_pattern: root.join("core_pattern"),
            limits: root.join("limits"),
            coredump_conf: root.join("coredump.conf"),
            coredump_drop_ins: root.join("coredump.conf.d"),
        }
    }

    /// The paths of a Linux host.
    pub fn system() -> Self {
        Self {
            swaps: PathBuf::from("/proc/swaps"),
            core_pattern: PathBuf::from("/proc/sys/kernel/core_pattern"),
            limits: PathBuf::from("/proc/self/limits"),
            coredump_conf: PathBuf::from("/etc/systemd/coredump.conf"),
            coredump_drop_ins: PathBuf::from("/etc/systemd/coredump.conf.d"),
        }
    }
}

/// The facts as read; `None` is a fact that could not be read.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CustodyFacts {
    /// Whether any swap area is active.
    pub swap_active: Option<bool>,
    /// The `core_pattern` text.
    pub core_pattern: Option<String>,
    /// Whether the soft and hard core size limits are both zero.
    pub core_limit_zero: Option<bool>,
    /// The effective `Storage=` value of `coredump.conf`.
    pub coredump_storage: Option<String>,
    /// The effective `ProcessSizeMax=` value of `coredump.conf`.
    pub coredump_process_size_max: Option<String>,
}

impl CustodyFacts {
    /// Reads every fact from `paths`. Blocking file reads.
    pub fn read(paths: &CustodyPaths) -> Self {
        let (storage, size) = coredump_settings(paths);
        Self {
            swap_active: fs::read_to_string(&paths.swaps)
                .ok()
                .map(|text| text.lines().filter(|line| !line.trim().is_empty()).count() > 1),
            core_pattern: fs::read_to_string(&paths.core_pattern)
                .ok()
                .map(|text| text.trim_end_matches(['\n', '\r']).to_owned()),
            core_limit_zero: fs::read_to_string(&paths.limits)
                .ok()
                .and_then(|text| core_limit_is_zero(&text)),
            coredump_storage: storage,
            coredump_process_size_max: size,
        }
    }
}

/// Whether `Max core size` of a `/proc/<pid>/limits` text has a zero soft and hard limit; `None`
/// when the text has no such row.
fn core_limit_is_zero(text: &str) -> Option<bool> {
    let row = text
        .lines()
        .find_map(|line| line.strip_prefix("Max core size"))?;
    let mut columns = row.split_whitespace();
    let (soft, hard) = (columns.next()?, columns.next()?);
    Some(soft == "0" && hard == "0")
}

/// The effective `Storage` and `ProcessSizeMax` of the `[Coredump]` section: the main file, then
/// each drop-in in name order, the last assignment of a key winning and an empty one resetting it.
fn coredump_settings(paths: &CustodyPaths) -> (Option<String>, Option<String>) {
    let mut files = vec![paths.coredump_conf.clone()];
    if let Ok(entries) = fs::read_dir(&paths.coredump_drop_ins) {
        let mut drop_ins: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "conf")
            })
            .collect();
        drop_ins.sort();
        files.extend(drop_ins);
    }
    let (mut storage, mut size) = (None, None);
    for file in files {
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        apply_coredump_file(&text, &mut storage, &mut size);
    }
    (storage, size)
}

fn apply_coredump_file(text: &str, storage: &mut Option<String>, size: &mut Option<String>) {
    let mut in_section = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_section = line == "[Coredump]";
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| in_section) else {
            continue;
        };
        let value = Some(value.trim().to_owned()).filter(|value| !value.is_empty());
        match key.trim() {
            "Storage" => *storage = value,
            "ProcessSizeMax" => *size = value,
            _ => {}
        }
    }
}

/// The pure decision: every fact must be present and as required, in the order of
/// [`CustodyCause`].
pub fn check(facts: &CustodyFacts) -> Result<(), CustodyRefusal> {
    let refuse = |cause| Err(CustodyRefusal { cause });
    if facts.swap_active != Some(false) {
        return refuse(CustodyCause::Swap);
    }
    if facts.core_pattern.as_deref() != Some(DISCARD_CORE_PATTERN) {
        return refuse(CustodyCause::CorePattern);
    }
    if facts.core_limit_zero != Some(true) {
        return refuse(CustodyCause::CoreLimit);
    }
    if facts.coredump_storage.as_deref() != Some("none") {
        return refuse(CustodyCause::CoredumpStorage);
    }
    if facts.coredump_process_size_max.as_deref() != Some("0") {
        return refuse(CustodyCause::CoredumpProcessSize);
    }
    Ok(())
}

/// Runs the start check: reads the facts under [`CustodyMode::Enforced`], reads nothing under
/// [`CustodyMode::Preview`]. Blocking file reads.
pub fn verify(mode: CustodyMode, paths: &CustodyPaths) -> Result<CustodyOutcome, CustodyRefusal> {
    match mode {
        CustodyMode::Preview => Ok(CustodyOutcome::Relaxed),
        CustodyMode::Enforced => {
            check(&CustodyFacts::read(paths)).map(|()| CustodyOutcome::Verified)
        }
    }
}
