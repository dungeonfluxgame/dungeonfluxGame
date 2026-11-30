use std::path::PathBuf;

use crate::options::{
    DEFAULT_KIND_DIRECTORY, DEFAULT_PACKAGE_DIRECTORY, DEFAULT_PLAYGROUND_DIRECTORY, DEFAULT_PORT,
    OptionError, parse_dev_arguments, parse_serve_options,
};

fn strings(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

#[test]
fn serve_without_options_uses_the_defaults() {
    let options = parse_serve_options(&[]).expect("parses");
    assert_eq!(options.port, DEFAULT_PORT);
    assert_eq!(
        options.kind_directory,
        PathBuf::from(DEFAULT_KIND_DIRECTORY)
    );
    assert_eq!(
        options.playground_directory,
        PathBuf::from(DEFAULT_PLAYGROUND_DIRECTORY)
    );
    assert_eq!(
        options.package_directory,
        PathBuf::from(DEFAULT_PACKAGE_DIRECTORY)
    );
    assert_eq!(options.telemetry_root, None);
    assert!(!options.records_moves);
    assert!(options.echoes_lines);
}

#[test]
fn serve_reads_the_telemetry_root_and_refuses_it_without_a_value() {
    let options = parse_serve_options(&strings(&["--telemetry", "t"])).expect("parses");
    assert_eq!(options.telemetry_root, Some(PathBuf::from("t")));
    assert_eq!(
        parse_serve_options(&strings(&["--telemetry"])),
        Err(OptionError::MissingValue("--telemetry"))
    );
    assert!(crate::options::SERVE_USAGE.contains("--telemetry DIR"));
}

#[test]
fn the_player_listener_is_off_unless_its_port_is_given() {
    assert_eq!(parse_serve_options(&[]).expect("parses").players_port, None);
    let options = parse_serve_options(&strings(&["--players", "7880"])).expect("parses");
    assert_eq!(options.players_port, Some(7880));
    assert_eq!(
        parse_serve_options(&strings(&["--players"])),
        Err(OptionError::MissingValue("--players"))
    );
    assert_eq!(
        parse_serve_options(&strings(&["--players", "phone"])),
        Err(OptionError::BadPort("phone".to_owned()))
    );
}

#[test]
fn serve_reads_each_option() {
    let options = parse_serve_options(&strings(&[
        "--port",
        "9000",
        "--kinds",
        "k",
        "--playground",
        "p",
        "--package",
        "q",
        "--moves",
        "--quiet",
    ]))
    .expect("parses");
    assert_eq!(options.port, 9000);
    assert_eq!(options.kind_directory, PathBuf::from("k"));
    assert_eq!(options.playground_directory, PathBuf::from("p"));
    assert_eq!(options.package_directory, PathBuf::from("q"));
    assert!(options.records_moves);
    assert!(!options.echoes_lines);
}

#[test]
fn a_port_that_is_not_a_port_is_refused_with_its_text() {
    for bad in ["x", "-1", "65536", ""] {
        assert_eq!(
            parse_serve_options(&strings(&["--port", bad])),
            Err(OptionError::BadPort(bad.to_owned())),
            "{bad}"
        );
    }
}

#[test]
fn port_zero_is_allowed_for_an_ephemeral_port() {
    assert_eq!(
        parse_serve_options(&strings(&["--port", "0"]))
            .expect("parses")
            .port,
        0
    );
}

#[test]
fn an_option_without_its_value_and_an_unknown_option_are_refused() {
    assert_eq!(
        parse_serve_options(&strings(&["--port"])),
        Err(OptionError::MissingValue("--port"))
    );
    assert_eq!(
        parse_serve_options(&strings(&["--kinds"])),
        Err(OptionError::MissingValue("--kinds"))
    );
    assert_eq!(
        parse_serve_options(&strings(&["--playground"])),
        Err(OptionError::MissingValue("--playground"))
    );
    assert_eq!(
        parse_serve_options(&strings(&["--package"])),
        Err(OptionError::MissingValue("--package"))
    );
    assert_eq!(
        parse_serve_options(&strings(&["--loud"])),
        Err(OptionError::Unknown("--loud".into()))
    );
}

#[test]
fn an_unknown_option_error_shows_the_usage() {
    assert!(
        OptionError::Unknown("--loud".into())
            .to_string()
            .contains("df-table serve")
    );
}

#[test]
fn dev_takes_the_port_from_the_flag_then_the_environment_then_the_default() {
    assert_eq!(
        parse_dev_arguments(&strings(&["--port", "9", "canvas"]), Some("5")),
        Ok((9, strings(&["canvas"])))
    );
    assert_eq!(
        parse_dev_arguments(&strings(&["canvas"]), Some("5")),
        Ok((5, strings(&["canvas"])))
    );
    assert_eq!(
        parse_dev_arguments(&strings(&["canvas"]), None),
        Ok((DEFAULT_PORT, strings(&["canvas"])))
    );
}

#[test]
fn dev_refuses_a_bad_environment_port_and_a_flag_with_no_value() {
    assert_eq!(
        parse_dev_arguments(&strings(&["canvas"]), Some("lots")),
        Err(OptionError::BadPort("lots".into()))
    );
    assert_eq!(
        parse_dev_arguments(&strings(&["--port"]), None),
        Err(OptionError::MissingValue("--port"))
    );
}

const PLACEMENT: &str = "11111111111111111111111111111111:7";

fn placed(extra: &[&str]) -> Vec<String> {
    let mut words = vec![
        "--expect-placement",
        PLACEMENT,
        "--bind",
        "127.0.0.1:7100",
        "--control",
        "127.0.0.1:7101",
        "--release",
        "release.json",
    ];
    words.extend_from_slice(extra);
    strings(&words)
}

#[test]
fn a_placed_start_reads_its_placement_and_both_addresses() {
    let options = parse_serve_options(&placed(&[])).expect("parses");
    let placed = options.placement.expect("a placed start");
    assert_eq!(placed.expected().generation, 7);
    assert_eq!(placed.bind(), "127.0.0.1:7100".parse().expect("an address"));
    assert_eq!(
        placed.control(),
        "127.0.0.1:7101".parse().expect("an address")
    );
    assert_eq!(placed.custody(), crate::custody::CustodyMode::Enforced);
    assert_eq!(parse_serve_options(&[]).expect("parses").placement, None);
}

#[test]
fn a_placed_start_needs_all_three_and_the_stray_ones_are_refused() {
    for (words, option) in [
        (
            &["--expect-placement", PLACEMENT, "--control", "127.0.0.1:1"][..],
            "--bind",
        ),
        (
            &["--expect-placement", PLACEMENT, "--bind", "127.0.0.1:1"][..],
            "--control",
        ),
        (&["--bind", "127.0.0.1:1"][..], "--bind"),
        (&["--control", "127.0.0.1:1"][..], "--control"),
        (&["--release", "r.json"][..], "--release"),
        (
            &[
                "--expect-placement",
                PLACEMENT,
                "--bind",
                "127.0.0.1:1",
                "--control",
                "127.0.0.1:2",
            ][..],
            "--release",
        ),
        (&["--custody-checks", "preview"][..], "--custody-checks"),
    ] {
        assert_eq!(
            parse_serve_options(&strings(words)),
            Err(OptionError::PlacedNeeds(option)),
            "{words:?}"
        );
    }
}

#[test]
fn a_placed_start_refuses_the_player_port_and_a_control_address_off_loopback() {
    assert_eq!(
        parse_serve_options(&placed(&["--players", "7880"])),
        Err(OptionError::PlacedRefuses("--players"))
    );
    assert_eq!(
        parse_serve_options(&strings(&[
            "--expect-placement",
            PLACEMENT,
            "--bind",
            "127.0.0.1:7100",
            "--control",
            "0.0.0.0:7101",
            "--release",
            "release.json",
        ])),
        Err(OptionError::NotLoopback("--control"))
    );
}

#[test]
fn the_relaxed_custody_mode_is_for_a_loopback_bind_only() {
    let options = parse_serve_options(&placed(&["--custody-checks", "preview"])).expect("parses");
    assert_eq!(
        options.placement.expect("placed").custody(),
        crate::custody::CustodyMode::Preview
    );
    assert_eq!(
        parse_serve_options(&strings(&[
            "--expect-placement",
            PLACEMENT,
            "--bind",
            "0.0.0.0:7100",
            "--control",
            "127.0.0.1:7101",
            "--release",
            "release.json",
            "--custody-checks",
            "preview",
        ])),
        Err(OptionError::NotLoopback(
            "--bind with --custody-checks preview"
        ))
    );
    assert_eq!(
        parse_serve_options(&placed(&["--custody-checks", "lax"])),
        Err(OptionError::BadCustody("lax".to_owned()))
    );
}

#[test]
fn a_malformed_placement_or_address_is_named_and_a_missing_value_is_refused() {
    for bad in [
        "",
        "1111:7",
        "11111111111111111111111111111111",
        "11111111111111111111111111111111:x",
        "00000000000000000000000000000000:1",
    ] {
        assert_eq!(
            parse_serve_options(&strings(&["--expect-placement", bad])),
            Err(OptionError::BadPlacement(bad.to_owned())),
            "{bad}"
        );
    }
    assert_eq!(
        parse_serve_options(&strings(&["--bind", "7100"])),
        Err(OptionError::BadAddress("7100".to_owned()))
    );
    for option in [
        "--expect-placement",
        "--bind",
        "--control",
        "--release",
        "--custody-checks",
    ] {
        assert_eq!(
            parse_serve_options(&strings(&[option])),
            Err(OptionError::MissingValue(option))
        );
    }
}

#[test]
fn placed_options_cannot_be_made_with_addresses_the_command_line_would_refuse() {
    use crate::custody::CustodyMode;
    use crate::options::PlacedOptions;
    let expected = parse_serve_options(&placed(&[]))
        .expect("parses")
        .placement
        .expect("placed")
        .expected()
        .to_owned();
    let address = |text: &str| text.parse().expect("an address");
    let make = |bind: &str, control: &str, custody| {
        PlacedOptions::new(
            expected,
            address(bind),
            address(control),
            PathBuf::from("release.json"),
            custody,
        )
    };
    assert!(make("127.0.0.1:1", "127.0.0.1:2", CustodyMode::Enforced).is_ok());
    assert_eq!(
        make("127.0.0.1:1", "0.0.0.0:2", CustodyMode::Enforced).err(),
        Some(OptionError::NotLoopback("--control"))
    );
    assert!(make("[::1]:1", "[::1]:2", CustodyMode::Preview).is_ok());
    assert_eq!(
        make("0.0.0.0:1", "127.0.0.1:2", CustodyMode::Preview).err(),
        Some(OptionError::NotLoopback(
            "--bind with --custody-checks preview"
        ))
    );
    assert!(make("0.0.0.0:1", "127.0.0.1:2", CustodyMode::Enforced).is_ok());
}
