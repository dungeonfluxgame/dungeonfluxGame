use df_playground::timeline::TimelineKind;

use crate::command::{
    Command, CommandError, EventsRead, TimelineRead, VERBS, parse, parse_script_line, split_words,
    usage_text,
};
use crate::observe::EventLevel;
use crate::server::request::LineArea;
use crate::wire::{EffectRequest, ValueForm};

fn words(line: &str) -> Vec<String> {
    split_words(line).expect("the line splits")
}

fn effects(line: &str) -> Vec<EffectRequest> {
    let Command::Effects(requests) = parse(&words(line)).expect("parses") else {
        panic!("expected effects");
    };
    requests
}

#[test]
fn a_quoted_value_with_spaces_stays_one_word() {
    assert_eq!(
        words(r#"spawn character pip name="Pip the Brave" x=20"#),
        vec!["spawn", "character", "pip", "name=Pip the Brave", "x=20"]
    );
}

#[test]
fn an_unclosed_quote_is_refused() {
    assert_eq!(
        split_words(r#"spawn character pip name="Pip"#),
        Err(CommandError::UnclosedQuote)
    );
}

#[test]
fn spawn_puts_position_in_the_request_and_everything_else_in_fields_as_text() {
    let requests = effects("spawn character pip x=20 y=30 name=Pip hit_points=7");
    let EffectRequest::Spawn {
        id,
        kind,
        x,
        y,
        fields,
        values,
    } = &requests[0]
    else {
        panic!("expected a spawn");
    };
    assert_eq!((id.as_str(), kind.as_str()), ("pip", "character"));
    assert_eq!((*x, *y), (Some(20.0), Some(30.0)));
    assert_eq!(fields.get("hit_points"), Some(&serde_json::json!("7")));
    assert_eq!(*values, ValueForm::Text);
}

#[test]
fn spawn_without_a_kind_and_an_id_shows_its_usage() {
    assert!(matches!(
        parse(&words("spawn character")),
        Err(CommandError::Usage(_))
    ));
}

#[test]
fn a_position_that_is_not_a_finite_number_is_refused_by_name() {
    for bad in ["left", "nan", "NaN", "inf", "-inf", "1e999"] {
        assert_eq!(
            parse(&words(&format!("spawn character pip x={bad}"))),
            Err(CommandError::BadNumber {
                what: "x",
                text: bad.into()
            }),
            "{bad}"
        );
    }
    assert!(matches!(
        parse(&words("move pip nan 5")),
        Err(CommandError::BadNumber { .. })
    ));
}

#[test]
fn a_field_without_an_equals_sign_is_refused() {
    assert_eq!(
        parse(&words("spawn character pip name")),
        Err(CommandError::BadPair("name".into()))
    );
}

#[test]
fn a_key_given_twice_is_refused_instead_of_keeping_the_last() {
    assert_eq!(
        parse(&words("spawn character pip name=a name=b")),
        Err(CommandError::DuplicateKey("name".into()))
    );
    assert_eq!(
        parse(&words("spawn character pip x=1 x=2")),
        Err(CommandError::DuplicateKey("x".into()))
    );
}

#[test]
fn set_sends_one_request_per_pair() {
    let requests = effects("set pip hit_points=3 name=Pippin");
    assert_eq!(requests.len(), 2);
    assert!(matches!(&requests[0], EffectRequest::Set { field, .. } if field == "hit_points"));
    assert!(matches!(&requests[1], EffectRequest::Set { value, .. } if value == "Pippin"));
    assert!(matches!(
        parse(&words("set pip")),
        Err(CommandError::Usage(_))
    ));
}

#[test]
fn move_needs_an_id_and_two_numbers() {
    assert_eq!(
        effects("move pip 10 20"),
        vec![EffectRequest::Move {
            id: "pip".into(),
            x: 10.0,
            y: 20.0
        }]
    );
    assert!(matches!(
        parse(&words("move pip 10")),
        Err(CommandError::Usage(_))
    ));
}

#[test]
fn despawn_takes_several_ids_and_clear_takes_none() {
    assert_eq!(effects("despawn a b c").len(), 3);
    assert_eq!(effects("clear"), vec![EffectRequest::Clear {}]);
    assert!(matches!(
        parse(&words("despawn")),
        Err(CommandError::Usage(_))
    ));
}

#[test]
fn events_may_name_the_last_line_already_seen_or_ask_for_the_newest() {
    assert_eq!(
        parse(&words("events")),
        Ok(Command::Events(EventsRead::default()))
    );
    assert_eq!(
        parse(&words("events 12")),
        Ok(Command::Events(EventsRead {
            after: Some(12),
            ..EventsRead::default()
        }))
    );
    assert!(matches!(
        parse(&words("events soon")),
        Err(CommandError::BadNumber { .. })
    ));
    assert!(matches!(
        parse(&words("events 1 2")),
        Err(CommandError::Usage(_))
    ));
}

#[test]
fn the_plain_commands_parse() {
    assert_eq!(parse(&words("canvas")), Ok(Command::Canvas));
    assert_eq!(parse(&words("kinds")), Ok(Command::Kinds));
    assert_eq!(parse(&words("reload")), Ok(Command::Reload));
    assert_eq!(parse(&words("help")), Ok(Command::Help));
    assert!(matches!(
        parse(&words("script a.txt")),
        Ok(Command::Script(_))
    ));
    assert!(matches!(
        parse(&words("script")),
        Err(CommandError::Usage(_))
    ));
}

#[test]
fn an_unknown_word_and_an_empty_line_are_refused() {
    assert_eq!(
        parse(&words("dance")),
        Err(CommandError::Unknown("dance".into()))
    );
    assert_eq!(parse(&[]), Err(CommandError::Empty));
}

#[test]
fn a_script_line_may_not_run_another_script_or_ask_for_help() {
    assert_eq!(
        parse_script_line(&words("script other.txt")),
        Err(CommandError::NotAllowedInScript("script"))
    );
    assert_eq!(
        parse_script_line(&words("help")),
        Err(CommandError::NotAllowedInScript("help"))
    );
    assert!(parse_script_line(&words("kinds")).is_ok());
}

#[test]
fn the_help_text_names_every_command_and_the_rules_of_a_multi_effect_command() {
    let help = usage_text();
    for name in [
        "spawn", "set", "move", "despawn", "clear", "canvas", "kinds", "events", "reload",
        "script", "help",
    ] {
        assert!(help.contains(name), "{name}");
    }
    assert!(help.contains("applied in order and every failure is reported"));
    assert!(help.contains("a script stops at its first failing line"));
}

fn playground_changes(line: &str) -> Vec<df_playground::controls::ControlsChange> {
    let Command::PlaygroundSet(changes) = parse(&words(line)).expect("parses") else {
        panic!("expected playground changes");
    };
    changes
}

#[test]
fn playground_alone_shows_and_set_reads_each_key_by_its_choices() {
    use df_playground::controls::{ControlsChange, Device};
    use df_playground::copy::ReadingPace;
    assert_eq!(parse(&words("playground")), Ok(Command::Playground));
    assert_eq!(
        playground_changes(
            "playground set fixture=a.json device=tv pace=slow \
             status=rolling unavailable=true grid=off"
        ),
        vec![
            ControlsChange::Fixture("a.json".into()),
            ControlsChange::Device(Device::Tv),
            ControlsChange::Pace(ReadingPace::Slow),
            ControlsChange::Status("rolling".into()),
            ControlsChange::ShowUnavailable(true),
            ControlsChange::ShowGrid(false),
        ]
    );
    assert_eq!(
        playground_changes("playground set zoom_limit=pixels"),
        vec![ControlsChange::ZoomLimit(
            df_playground::controls::ZoomLimit::Pixels
        )]
    );
}

#[test]
fn a_playground_value_that_is_not_a_choice_names_the_key_and_the_choices() {
    for (line, key) in [
        ("playground set device=watch", "device"),
        ("playground set pace=sleepy", "pace"),
        ("playground set grid=maybe", "grid"),
        ("playground set unavailable=2", "unavailable"),
        ("playground set zoom_limit=sharp", "zoom_limit"),
    ] {
        let error = parse(&words(line)).expect_err("refused");
        assert!(
            matches!(&error, CommandError::BadChoice { key: found, .. } if found == key),
            "{line}"
        );
    }
    let unknown = parse(&words("playground set loudness=3")).expect_err("refused");
    assert!(unknown.to_string().contains("fixture=<name>"));
}

#[test]
fn playground_set_needs_pairs_and_refuses_a_key_given_twice() {
    assert!(matches!(
        parse(&words("playground set")),
        Err(CommandError::Usage(_))
    ));
    assert!(matches!(
        parse(&words("playground show")),
        Err(CommandError::Usage(_))
    ));
    assert_eq!(
        parse(&words("playground set grid=on grid=off")),
        Err(CommandError::DuplicateKey("grid".into()))
    );
}

#[test]
fn fixture_commands_take_a_name_and_for_write_a_file() {
    assert_eq!(parse(&words("fixtures")), Ok(Command::Fixtures));
    assert_eq!(
        parse(&words("fixture show tavern")),
        Ok(Command::FixtureShow("tavern".into()))
    );
    assert_eq!(
        parse(&words("fixture remove tavern")),
        Ok(Command::FixtureRemove("tavern".into()))
    );
    assert_eq!(
        parse(&words("fixture write tavern scene.json")),
        Ok(Command::FixtureWrite {
            name: "tavern".into(),
            path: "scene.json".into()
        })
    );
    for line in [
        "fixture",
        "fixture show",
        "fixture write tavern",
        "fixture burn tavern",
        "fixtures all",
    ] {
        assert!(
            matches!(parse(&words(line)), Err(CommandError::Usage(_))),
            "{line}"
        );
    }
}

#[test]
fn the_help_text_lists_the_playground_and_fixture_commands() {
    let help = usage_text();
    for text in [
        "playground",
        "fixtures",
        "fixture show",
        "device=both|tv|phone",
    ] {
        assert!(help.contains(text), "{text}");
    }
}

#[test]
fn repl_clients_and_fixtures_with_stray_words_answer_with_their_usage_not_unknown_command() {
    for (line, usage) in [
        ("repl now", "repl"),
        ("repl --port 7878", "repl"),
        ("fixtures x", "fixtures"),
    ] {
        assert_eq!(
            parse(&words(line)),
            Err(CommandError::Usage(usage)),
            "{line}"
        );
    }
    assert_eq!(parse(&words("repl")), Ok(Command::Repl));
    assert_eq!(parse(&words("clients")), Ok(Command::Clients));
    assert_eq!(parse(&words("fixtures")), Ok(Command::Fixtures));
}

#[test]
fn the_help_text_and_the_errors_are_built_from_the_limit_constants() {
    use df_playground::limits::{
        MAXIMUM_CAMERA_MS, MAXIMUM_TRANSITION_MS, MAXIMUM_ZOOM_PERCENT, MINIMUM_ZOOM_PERCENT,
    };
    let help = usage_text();
    assert!(
        help.contains(&format!("ms=0-{MAXIMUM_TRANSITION_MS}")),
        "{help}"
    );
    assert!(
        help.contains(&format!(
            "{MINIMUM_ZOOM_PERCENT} to {MAXIMUM_ZOOM_PERCENT} percent, \
             over is 0 to {MAXIMUM_CAMERA_MS} ms"
        )),
        "{help}"
    );
    let Err(CommandError::BadChoice { allowed, .. }) = parse(&words(&format!(
        "wait {}",
        u64::from(u32::MAX) * 100_000_000
    ))) else {
        panic!("refused");
    };
    assert!(
        allowed.contains(&crate::limits::MAXIMUM_WAIT_MS.to_string()),
        "{allowed}"
    );
    let Err(CommandError::BadChoice { allowed, .. }) =
        parse(&words("playground cycle a b times=0"))
    else {
        panic!("refused");
    };
    assert!(
        allowed.contains(&crate::limits::MAXIMUM_CYCLES.to_string()),
        "{allowed}"
    );
}

/// Every top-level verb table `parse` dispatches on, with its name for the failure message.
fn verb_tables() -> [(&'static str, &'static [&'static str]); 4] {
    [
        ("command::VERBS", &crate::command::VERBS),
        ("engine::VERBS", &crate::engine::VERBS),
        (
            "scene_builder::cli::VERBS",
            &crate::scene_builder::cli::VERBS,
        ),
        ("director::cli::VERBS", &crate::director::cli::VERBS),
    ]
}

#[test]
fn no_top_level_verb_is_claimed_by_two_verb_tables() {
    let mut owners = std::collections::BTreeMap::new();
    for (table, verbs) in verb_tables() {
        for verb in verbs {
            if let Some(earlier) = owners.insert(*verb, table) {
                panic!("'{verb}' is in both {earlier} and {table}");
            }
        }
    }
    for verb in crate::command::VERBS {
        assert_ne!(
            parse(&words(verb)),
            Err(CommandError::Unknown(verb.to_owned())),
            "{verb} is in command::VERBS but parse does not match it"
        );
    }
}

#[test]
fn the_help_text_starts_an_entry_with_every_top_level_verb() {
    let help = usage_text();
    for (table, verbs) in verb_tables() {
        for verb in verbs {
            let entry_start = format!("\n  {verb}");
            assert!(
                help.contains(&entry_start),
                "{verb} of {table} has no help entry"
            );
        }
    }
}

/// Every sub-verb `scene` accepts.
const SCENE_SUB_VERBS: [&str; 33] = [
    "caption",
    "caption-clear",
    "party",
    "choices",
    "image",
    "image-clear",
    "slide",
    "camera",
    "camera-reset",
    "camera-on",
    "cast",
    "cue",
    "music",
    "music-stop",
    "sound",
    "reset",
    "narration",
    "seat",
    "seats",
    "logo",
    "clues",
    "roll",
    "roll-clear",
    "lobby",
    "loading",
    "roleplay",
    "pill",
    "home",
    "start",
    "build",
    "show",
    "lookahead",
    "timing",
];

#[test]
fn the_scene_usage_names_every_sub_verb_the_scene_parser_accepts() {
    let Err(CommandError::Usage(scene_usage)) = parse(&words("scene")) else {
        panic!("scene alone answers with its usage");
    };
    let named: Vec<&str> = scene_usage
        .trim_start_matches("scene ")
        .split(" | ")
        .filter_map(|entry| entry.split_whitespace().next())
        .collect();
    for verb in SCENE_SUB_VERBS {
        assert!(
            named.contains(&verb),
            "{verb} is missing from: {scene_usage}"
        );
        assert_ne!(
            parse(&words(&format!("scene {verb}"))),
            Err(CommandError::Usage(scene_usage)),
            "scene {verb} is not accepted by the scene parser"
        );
    }
    assert_eq!(named.len(), SCENE_SUB_VERBS.len(), "{named:?}");
}

fn area(text: &str) -> LineArea {
    LineArea::new(text).expect("an area")
}

#[test]
fn events_take_an_area_and_a_limit_beside_the_sequence() {
    assert_eq!(
        parse(&words("events 5 area=LOCATE limit=10")),
        Ok(Command::Events(EventsRead {
            after: Some(5),
            area: Some(area("LOCATE")),
            limit: Some(10),
        }))
    );
    assert_eq!(
        parse(&words("events limit=3 area=HOST")),
        Ok(Command::Events(EventsRead {
            after: None,
            area: Some(area("HOST")),
            limit: Some(3),
        }))
    );
}

#[test]
fn events_refuse_a_bad_area_a_zero_limit_an_unknown_key_and_a_repeat() {
    for line in [
        "events area=locate",
        "events area=",
        "events limit=0",
        "events limit=x",
    ] {
        assert!(
            matches!(parse(&words(line)), Err(CommandError::BadChoice { .. })),
            "{line}"
        );
    }
    assert!(matches!(
        parse(&words("events colour=red")),
        Err(CommandError::BadChoice { .. })
    ));
    assert!(matches!(
        parse(&words("events area=A area=B")),
        Err(CommandError::DuplicateKey(_))
    ));
    assert!(matches!(
        parse(&words("events 1 2 area=A")),
        Err(CommandError::Usage(usage)) if usage.starts_with("events ")
    ));
}

#[test]
fn events_level_reads_or_sets_the_level() {
    assert_eq!(
        parse(&words("events level")),
        Ok(Command::EventsLevel(None))
    );
    assert_eq!(
        parse(&words("events level verbose")),
        Ok(Command::EventsLevel(Some(EventLevel::Verbose)))
    );
    assert_eq!(
        parse(&words("events level always")),
        Ok(Command::EventsLevel(Some(EventLevel::Always)))
    );
    assert!(matches!(
        parse(&words("events level loud")),
        Err(CommandError::BadChoice { key, .. }) if key == "level"
    ));
    assert!(matches!(
        parse(&words("events level always now")),
        Err(CommandError::Usage(_))
    ));
}

#[test]
fn host_status_and_frame_have_their_own_grammar() {
    assert_eq!(parse(&words("host status")), Ok(Command::HostStatus));
    for line in ["host", "host status now", "host reboot"] {
        assert_eq!(
            parse(&words(line)),
            Err(CommandError::Usage("host status")),
            "{line}"
        );
    }
    assert_eq!(parse(&words("frame")), Ok(Command::Frame { after: None }));
    assert_eq!(
        parse(&words("frame after=7")),
        Ok(Command::Frame { after: Some(7) })
    );
    assert!(matches!(
        parse(&words("frame after=soon")),
        Err(CommandError::BadNumber { .. })
    ));
    assert!(matches!(
        parse(&words("frame 7")),
        Err(CommandError::BadPair(_))
    ));
}

#[test]
fn clients_read_one_page_or_its_timeline() {
    assert_eq!(
        parse(&words("clients page-1a2b3c4d")),
        Ok(Command::ClientShow("page-1a2b3c4d".to_owned()))
    );
    assert_eq!(
        parse(&words("clients timeline page-1a2b3c4d kind=line")),
        Ok(Command::ClientsTimeline(TimelineRead {
            client: "page-1a2b3c4d".to_owned(),
            kind: Some(TimelineKind::Line),
            after: None,
        }))
    );
    assert_eq!(
        parse(&words("clients timeline cli after=12 kind=camera")),
        Ok(Command::ClientsTimeline(TimelineRead {
            client: "cli".to_owned(),
            kind: Some(TimelineKind::Camera),
            after: Some(12),
        }))
    );
}

#[test]
fn clients_refuse_a_bad_name_kind_or_sequence() {
    assert!(matches!(
        parse(&words("clients bad/name")),
        Err(CommandError::BadChoice { key, .. }) if key == "client"
    ));
    assert!(matches!(
        parse(&words("clients timeline page-1 kind=sparkle")),
        Err(CommandError::BadChoice { key, .. }) if key == "kind"
    ));
    assert!(matches!(
        parse(&words("clients timeline page-1 after=x")),
        Err(CommandError::BadNumber { .. })
    ));
    assert!(matches!(
        parse(&words("clients timeline")),
        Err(CommandError::Usage(usage)) if usage.starts_with("clients ")
    ));
    assert!(matches!(
        parse(&words("clients one two")),
        Err(CommandError::Usage(_))
    ));
}

#[test]
fn every_timeline_kind_is_in_the_clients_usage() {
    let CommandError::Usage(usage) = parse(&words("clients timeline")).expect_err("usage") else {
        panic!("expected the usage line");
    };
    for kind in TimelineKind::ALL {
        assert!(usage.contains(kind.key()), "{}", kind.key());
    }
}

#[test]
fn media_head_takes_one_plain_name() {
    assert_eq!(
        parse(&words("media head x.png")),
        Ok(Command::MediaHead("x.png".to_owned()))
    );
    assert!(matches!(
        parse(&words("media head ../x.png")),
        Err(CommandError::BadChoice { key, .. }) if key == "name"
    ));
    assert!(matches!(
        parse(&words("media head")),
        Err(CommandError::Usage(usage)) if usage.contains("media head <name>")
    ));
}

#[test]
fn services_takes_no_words() {
    assert!(matches!(
        parse(&words("services")),
        Ok(Command::Services(_))
    ));
    assert_eq!(
        parse(&words("services now")),
        Err(CommandError::Usage("services"))
    );
}

#[test]
fn the_new_verbs_are_listed_once_and_helped() {
    let help = usage_text();
    for verb in ["host", "frame", "services", "events", "clients"] {
        assert_eq!(
            VERBS.iter().filter(|name| **name == verb).count(),
            1,
            "{verb}"
        );
    }
    for fragment in [
        "events [after] [area=AREA] [limit=N] | events level [always|verbose]",
        "host status",
        "frame [after=N]",
        "media head <name>",
        "clients [<client>] | clients timeline <client>",
        "lookahead ... | timing ...",
    ] {
        assert!(help.contains(fragment), "{fragment}");
    }
}

#[test]
fn scene_timing_reaches_the_scene_builder() {
    assert!(matches!(
        parse(&words("scene timing set interval_s 30")),
        Ok(Command::SceneBuilder(_))
    ));
}

#[test]
fn the_explore_verbs_reach_their_own_parsers_through_the_top_level_router() {
    use crate::movement::cli::MoveCommand;
    use crate::persona::PersonaCommand;
    use crate::persona::intent::IntentCommand;
    use crate::persona::story_narrate::Moment;
    use crate::world::WorldCommand;
    let parsed = |line: &str| parse(&words(line)).unwrap_or_else(|error| panic!("{line}: {error}"));
    let Command::Move(MoveCommand::Approach { character, options }) = parsed(
        "move approach hero-11 target=behind \"toward=the road behind\" distance=on_the_horizon \
         step=0 from=roam-00-hero-11 plate=explore-01-a01-s00",
    ) else {
        panic!("move approach is the movement verb, not an element's move");
    };
    assert_eq!((character.as_str(), options.ask.step), ("hero-11", 0));
    let Command::World(WorldCommand::Arrive(request)) =
        parsed("world arrive roam-00-hero-11 the road before the gate | an open gate")
    else {
        panic!("world arrive");
    };
    assert_eq!(request.place.id, "roam-00-hero-11");
    assert!(matches!(
        parsed("persona intent scene hero-11"),
        Command::Persona(PersonaCommand::Intent(IntentCommand::Scene(_)))
    ));
    let Command::Persona(PersonaCommand::Intent(IntentCommand::Judge(request))) =
        parsed("persona intent \"way=town|into this town\" hero-11 I walk into town")
    else {
        panic!("persona intent");
    };
    assert_eq!(
        (request.line.as_str(), request.ways.len()),
        ("I walk into town", 1)
    );
    for (line, moment) in [
        (
            "persona story narrate hero=hero-11 \"deed=I look back\" \"sees=a signboard\" \
             roam-00 look",
            Moment::Look,
        ),
        (
            "persona story narrate hero=hero-11 \"deed=I sit\" roam-00 act",
            Moment::Act,
        ),
    ] {
        let Command::Persona(PersonaCommand::StoryNarrate {
            moment: got, told, ..
        }) = parsed(line)
        else {
            panic!("{line}");
        };
        assert_eq!(got, moment);
        assert_eq!(told.hero.as_deref(), Some("hero-11"));
        assert_eq!(told.seen.len(), usize::from(moment == Moment::Look));
    }
    // The perception a look searches the picture with.
    assert!(matches!(
        parsed("persona perceive hero-11 mode=study \"recent=hero-11: the sign\" \"scene=a gate\""),
        Command::Persona(PersonaCommand::Perceive(_))
    ));
    // The search of a plate for a named thing.
    let Command::MediaLocate(crate::locate::cli::MediaLocate::Find { picture, noun }) =
        parsed("media locate find roam-00-hero-11.png hanging signboard")
    else {
        panic!("media locate find");
    };
    assert_eq!(
        (picture.as_str(), noun.as_str()),
        ("roam-00-hero-11.png", "hanging signboard")
    );
    // An element's move still reads as one.
    assert!(matches!(parsed("move door 1 2"), Command::Effects(_)));
}
