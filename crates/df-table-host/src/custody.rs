//! The custody start check (`planning/hosted-placement.md` 5.1): a placed host receives provider
//! keys on its stdin, so it starts only on a machine that cannot write them to disk by swap or
//! by a crash dump. It fails closed: a fact that cannot be read is a refusal.
//!
//! What it checks, as typed facts read from the files the kernel and systemd publish:
//! no active swap (`/proc/swaps`: the header and no area), the unit's own swap limit of zero
//! (`memory.swap.max` of the cgroup `/proc/self/cgroup` names, the unit's `MemorySwapMax=0`),
//! `core_pattern` exactly `|/bin/false`, a core size limit of zero (`/proc/self/limits`, the
//! unit's `LimitCORE=0`), and `Storage=none` and `ProcessSizeMax=0` in `coredump.conf` (a
//! drop-in overrides the file; the last assignment wins). Evidence that is empty, or that cannot
//! be listed or read (a drop-in directory that fails to list, a file that fails to read),
//! refuses. The paths are a value ([`CustodyPaths`]), so tests read fixtures. A relaxed mode
//! ([`CustodyMode::Preview`], the local-development run) skips the reads and says so; it is
//! chosen by an argument that the options accept only for a loopback `--bind`.
//!
//! The refusal exits `StartExit::CustodyRefused` (74); the cause rides in the host's last line.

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
    /// A swap area is active, or the list is empty or could not be read.
    Swap,
    /// The unit's `memory.swap.max` is not `0`, or could not be found or read.
    SwapLimit,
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
            Self::SwapLimit => "swap_limit",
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
    /// `/proc/self/cgroup`, which names this process's control group.
    pub cgroup_membership: PathBuf,
    /// `/sys/fs/cgroup`, under which the control group's `memory.swap.max` is.
    pub cgroup_root: PathBuf,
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
            cgroup_membership: root.join("cgroup"),
            cgroup_root: root.join("cg"),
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
            cgroup_membership: PathBuf::from("/proc/self/cgroup"),
            cgroup_root: PathBuf::from("/sys/fs/cgroup"),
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
    /// Whether the unit's `memory.swap.max` is `0`.
    pub swap_limit_zero: Option<bool>,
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
                .and_then(|text| swap_is_active(&text)),
            swap_limit_zero: swap_limit_is_zero(paths),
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

/// Whether the listing of `/proc/swaps` names an area: its header is always there, and an
/// empty listing is no evidence (`None`).
fn swap_is_active(text: &str) -> Option<bool> {
    let lines = text.lines().filter(|line| !line.trim().is_empty()).count();
    (lines > 0).then_some(lines > 1)
}

/// Whether the cgroup this process is in (cgroup v2, the `0::<path>` line) has `memory.swap.max`
/// of `0`; `None` when the control group, or its file, cannot be found or read.
fn swap_limit_is_zero(paths: &CustodyPaths) -> Option<bool> {
    let membership = fs::read_to_string(&paths.cgroup_membership).ok()?;
    let group = membership
        .lines()
        .find_map(|line| line.strip_prefix("0::"))?;
    let relative = group
        .trim()
        .strip_prefix('/')
        .filter(|path| !path.is_empty())?;
    if relative
        .split('/')
        .any(|part| matches!(part, "" | "." | ".."))
    {
        return None;
    }
    let limit =
        fs::read_to_string(paths.cgroup_root.join(relative).join("memory.swap.max")).ok()?;
    Some(limit.trim() == "0")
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
///
/// A file that does not exist is no evidence against (the main file and the drop-in directory
/// are optional); any other failure to list or read what exists makes both `None`.
fn coredump_settings(paths: &CustodyPaths) -> (Option<String>, Option<String>) {
    coredump_settings_read(paths).unwrap_or((None, None))
}

fn coredump_settings_read(paths: &CustodyPaths) -> Option<(Option<String>, Option<String>)> {
    let mut files = vec![paths.coredump_conf.clone()];
    match fs::read_dir(&paths.coredump_drop_ins) {
        Ok(entries) => {
            let mut drop_ins = Vec::new();
            for entry in entries {
                let path = entry.ok()?.path();
                if path
                    .extension()
                    .is_some_and(|extension| extension == "conf")
                {
                    drop_ins.push(path);
                }
            }
            drop_ins.sort();
            files.extend(drop_ins);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    let (mut storage, mut size) = (None, None);
    for file in files {
        match fs::read_to_string(&file) {
            Ok(text) => apply_coredump_file(&text, &mut storage, &mut size),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    Some((storage, size))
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
    if facts.swap_limit_zero != Some(true) {
        return refuse(CustodyCause::SwapLimit);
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
