use std::fs;
use std::path::Path;

use crate::custody::{
    CustodyCause, CustodyFacts, CustodyMode, CustodyOutcome, CustodyPaths, check, verify,
};

const SWAPS_EMPTY: &str = "Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n";
const SWAPS_ACTIVE: &str =
    "Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n/dev/sda2\tpartition\t1048572\t0\t-2\n";
const LIMITS_ZERO: &str = concat!(
    "Limit                     Soft Limit           Hard Limit           Units\n",
    "Max cpu time              unlimited            unlimited            seconds\n",
    "Max core size             0                    0                    bytes\n",
    "Max processes             63704                63704                processes\n",
);
const CONF_NONE: &str = "[Coredump]\nStorage=none\nProcessSizeMax=0\n";

/// Writes a machine that passes every fact, under `root`.
pub(crate) fn hardened(root: &Path) -> CustodyPaths {
    let paths = CustodyPaths::under(root);
    fs::write(
        &paths.cgroup_membership,
        "0::/system.slice/df-table.service
",
    )
    .expect("cgroup");
    let unit = paths.cgroup_root.join("system.slice/df-table.service");
    fs::create_dir_all(&unit).expect("the control group");
    fs::write(
        unit.join("memory.swap.max"),
        "0
",
    )
    .expect("swap limit");
    fs::write(&paths.swaps, SWAPS_EMPTY).expect("swaps");
    fs::write(&paths.core_pattern, "|/bin/false\n").expect("core pattern");
    fs::write(&paths.limits, LIMITS_ZERO).expect("limits");
    fs::write(&paths.coredump_conf, CONF_NONE).expect("coredump.conf");
    paths
}

fn refused(paths: &CustodyPaths) -> Option<CustodyCause> {
    check(&CustodyFacts::read(paths))
        .err()
        .map(|error| error.cause)
}

#[test]
fn a_machine_with_every_fact_as_required_passes() {
    let directory = tempfile::tempdir().expect("a directory");
    let paths = hardened(directory.path());
    assert_eq!(refused(&paths), None);
    assert_eq!(
        verify(CustodyMode::Enforced, &paths),
        Ok(CustodyOutcome::Verified)
    );
}

#[test]
fn each_fact_that_is_wrong_refuses_with_its_own_cause() {
    let cases: [(&str, &str, CustodyCause); 7] = [
        ("swaps", SWAPS_ACTIVE, CustodyCause::Swap),
        ("core_pattern", "core\n", CustodyCause::CorePattern),
        (
            "core_pattern",
            "|/usr/lib/systemd/systemd-coredump %P\n",
            CustodyCause::CorePattern,
        ),
        (
            "limits",
            "Max core size             0                    unlimited            bytes\n",
            CustodyCause::CoreLimit,
        ),
        (
            "coredump.conf",
            "[Coredump]\nStorage=external\nProcessSizeMax=0\n",
            CustodyCause::CoredumpStorage,
        ),
        (
            "coredump.conf",
            "[Coredump]\nStorage=none\nProcessSizeMax=2G\n",
            CustodyCause::CoredumpProcessSize,
        ),
        // A setting outside the [Coredump] section is not the coredump's.
        (
            "coredump.conf",
            "[Other]\nStorage=none\nProcessSizeMax=0\n",
            CustodyCause::CoredumpStorage,
        ),
    ];
    for (file, text, cause) in cases {
        let directory = tempfile::tempdir().expect("a directory");
        let paths = hardened(directory.path());
        fs::write(directory.path().join(file), text).expect("the wrong fact");
        assert_eq!(refused(&paths), Some(cause), "{file}: {text}");
    }
}

#[test]
fn a_fact_that_cannot_be_read_refuses() {
    let directory = tempfile::tempdir().expect("a directory");
    let paths = hardened(directory.path());
    for (file, cause) in [
        ("swaps", CustodyCause::Swap),
        ("core_pattern", CustodyCause::CorePattern),
        ("limits", CustodyCause::CoreLimit),
        ("coredump.conf", CustodyCause::CoredumpStorage),
    ] {
        let again = tempfile::tempdir().expect("a directory");
        let missing = hardened(again.path());
        fs::remove_file(again.path().join(file)).expect("removes it");
        assert_eq!(refused(&missing), Some(cause), "{file}");
    }
    // A machine that has none of the files (not Linux) is refused at the first fact.
    let nothing = tempfile::tempdir().expect("a directory");
    assert_eq!(
        verify(
            CustodyMode::Enforced,
            &CustodyPaths::under(&nothing.path().join("absent"))
        )
        .err()
        .map(|error| error.cause),
        Some(CustodyCause::Swap)
    );
    assert_eq!(refused(&paths), None);
}

#[test]
fn a_drop_in_overrides_the_main_file_and_the_last_assignment_wins() {
    let directory = tempfile::tempdir().expect("a directory");
    let paths = hardened(directory.path());
    fs::create_dir(&paths.coredump_drop_ins).expect("the drop-in directory");
    let drop_in = |name: &str, text: &str| {
        fs::write(paths.coredump_drop_ins.join(name), text).expect("a drop-in");
    };
    // The main file says none; a drop-in turns storage back on.
    drop_in("10-storage.conf", "[Coredump]\nStorage=external\n");
    assert_eq!(refused(&paths), Some(CustodyCause::CoredumpStorage));
    // A later drop-in, in name order, sets it to none again.
    drop_in("20-storage.conf", "[Coredump]\nStorage=none\n");
    assert_eq!(refused(&paths), None);
    // An empty assignment resets the key, which is then not `none`.
    drop_in("30-reset.conf", "[Coredump]\nProcessSizeMax=\n");
    assert_eq!(refused(&paths), Some(CustodyCause::CoredumpProcessSize));
    // Files that are not `.conf` are not read.
    drop_in("30-reset.conf.disabled", "[Coredump]\nStorage=external\n");
    fs::remove_file(paths.coredump_drop_ins.join("30-reset.conf")).expect("removes it");
    assert_eq!(refused(&paths), None);
}

#[test]
fn the_preview_mode_reads_nothing_and_says_the_checks_were_relaxed() {
    let directory = tempfile::tempdir().expect("a directory");
    let absent = CustodyPaths::under(&directory.path().join("absent"));
    assert_eq!(
        verify(CustodyMode::Preview, &absent),
        Ok(CustodyOutcome::Relaxed)
    );
    assert_eq!(CustodyOutcome::Relaxed.key(), "relaxed");
    assert_eq!(CustodyOutcome::Verified.key(), "verified");
}

#[test]
fn a_refusal_names_the_fact_and_never_a_value() {
    let directory = tempfile::tempdir().expect("a directory");
    let paths = hardened(directory.path());
    fs::write(&paths.core_pattern, "|/opt/secret-handler\n").expect("a pattern");
    let error = check(&CustodyFacts::read(&paths)).expect_err("refused");
    let text = format!("{error} {error:?}");
    assert!(text.contains("core_pattern"));
    assert!(!text.contains("secret-handler"));
}

#[test]
fn an_empty_swap_listing_is_no_evidence() {
    let directory = tempfile::tempdir().expect("a directory");
    let paths = hardened(directory.path());
    for text in [
        "", "

",
    ] {
        fs::write(&paths.swaps, text).expect("a listing");
        assert_eq!(refused(&paths), Some(CustodyCause::Swap), "{text:?}");
    }
}

#[test]
fn the_unit_must_have_a_swap_limit_of_zero_and_the_evidence_must_be_found() {
    let directory = tempfile::tempdir().expect("a directory");
    let paths = hardened(directory.path());
    let limit = paths
        .cgroup_root
        .join("system.slice/df-table.service/memory.swap.max");
    // Another limit.
    for text in [
        "max
", "1048576
", "",
    ] {
        fs::write(&limit, text).expect("a limit");
        assert_eq!(refused(&paths), Some(CustodyCause::SwapLimit), "{text:?}");
    }
    // No limit file, no control group line, the root group, or a group that climbs out.
    fs::remove_file(&limit).expect("removes it");
    assert_eq!(refused(&paths), Some(CustodyCause::SwapLimit));
    fs::write(
        &limit, "0
",
    )
    .expect("a limit");
    assert_eq!(refused(&paths), None);
    for membership in [
        "",
        "1:name=systemd:/x
",
        "0::/
",
        "0::/../../etc
",
        "0::
",
    ] {
        fs::write(&paths.cgroup_membership, membership).expect("membership");
        assert_eq!(
            refused(&paths),
            Some(CustodyCause::SwapLimit),
            "{membership:?}"
        );
    }
}

#[test]
fn a_drop_in_directory_or_file_that_cannot_be_read_refuses() {
    // The drop-in directory is not a directory: listing it fails, which is not "no drop-ins".
    let directory = tempfile::tempdir().expect("a directory");
    let paths = hardened(directory.path());
    fs::write(&paths.coredump_drop_ins, "not a directory").expect("a file");
    assert_eq!(refused(&paths), Some(CustodyCause::CoredumpStorage));
    // A drop-in that is a directory: reading it fails.
    let directory = tempfile::tempdir().expect("a directory");
    let paths = hardened(directory.path());
    fs::create_dir_all(paths.coredump_drop_ins.join("10-unreadable.conf")).expect("a directory");
    assert_eq!(refused(&paths), Some(CustodyCause::CoredumpStorage));
    // A main file that is a directory refuses too, though the drop-ins would have supplied both.
    let directory = tempfile::tempdir().expect("a directory");
    let paths = hardened(directory.path());
    fs::remove_file(&paths.coredump_conf).expect("removes it");
    fs::create_dir(&paths.coredump_conf).expect("a directory in its place");
    assert_eq!(refused(&paths), Some(CustodyCause::CoredumpStorage));
}

#[test]
fn a_missing_main_file_is_fine_when_a_drop_in_says_what_is_needed() {
    let directory = tempfile::tempdir().expect("a directory");
    let paths = hardened(directory.path());
    fs::remove_file(&paths.coredump_conf).expect("removes it");
    assert_eq!(refused(&paths), Some(CustodyCause::CoredumpStorage));
    fs::create_dir(&paths.coredump_drop_ins).expect("the directory");
    fs::write(paths.coredump_drop_ins.join("10-none.conf"), CONF_NONE).expect("a drop-in");
    assert_eq!(refused(&paths), None);
}
