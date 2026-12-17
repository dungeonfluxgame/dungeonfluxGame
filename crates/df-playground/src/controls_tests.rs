use crate::controls::{
    Controls, ControlsChange, ControlsChangeReply, ControlsError, ControlsReply, Device,
    FIXTURE_STATUS_KEY, FrameLimit, PlateTimer, StageResolution, Switch, Transition,
    TransitionStyle, ZoomLimit,
};
use crate::copy::ReadingPace;
use crate::fixture::Status;
use crate::fixtures::assert_keys_are_serde_names;
use crate::limits::{MAXIMUM_TRANSITION_MS, MAXIMUM_VOLUME_PERCENT};
use crate::sound_plan::AudioPrefs;

#[test]
fn by_default_both_devices_show_and_the_fixtures_own_status_is_used() {
    let controls = Controls::default();
    assert!(controls.device.shows_tv() && controls.device.shows_phone());
    assert_eq!(controls.status_key, FIXTURE_STATUS_KEY);
    assert_eq!(controls.status_for(&Status::Telling), Status::Telling);
}

#[test]
fn a_chosen_status_replaces_the_fixtures() {
    let controls = Controls {
        status_key: "reconnecting".to_owned(),
        ..Controls::default()
    };
    assert_eq!(controls.status_for(&Status::Ok), Status::Reconnecting);
}

#[test]
fn a_device_key_round_trips_and_an_unknown_key_is_refused() {
    for device in Device::ALL {
        assert_eq!(Device::from_key(device.key()), Some(device));
    }
    assert_eq!(Device::from_key("watch"), None);
}

#[test]
fn each_device_shows_only_its_own_screen() {
    assert!(Device::Tv.shows_tv() && !Device::Tv.shows_phone());
    assert!(Device::Phone.shows_phone() && !Device::Phone.shows_tv());
}

#[test]
fn a_change_is_written_and_read_as_a_change_and_a_value() {
    for (change, text) in [
        (
            ControlsChange::Device(Device::Tv),
            r#"{"change":"device","value":"tv"}"#,
        ),
        (
            ControlsChange::Pace(ReadingPace::Slow),
            r#"{"change":"pace","value":"slow"}"#,
        ),
        (
            ControlsChange::ShowGrid(true),
            r#"{"change":"show_grid","value":true}"#,
        ),
        (
            ControlsChange::Fixture("a.json".into()),
            r#"{"change":"fixture","value":"a.json"}"#,
        ),
    ] {
        assert_eq!(serde_json::to_string(&change).expect("writes"), text);
        assert_eq!(
            serde_json::from_str::<ControlsChange>(text).expect("reads"),
            change
        );
    }
}

#[test]
fn each_change_sets_its_own_control() {
    let mut controls = Controls::default();
    controls
        .apply(ControlsChange::Fixture("a.json".into()))
        .expect("applies");
    controls
        .apply(ControlsChange::Device(Device::Phone))
        .expect("applies");
    controls
        .apply(ControlsChange::Pace(ReadingPace::Fast))
        .expect("applies");
    controls
        .apply(ControlsChange::Status("rolling".into()))
        .expect("applies");
    controls
        .apply(ControlsChange::ShowUnavailable(true))
        .expect("applies");
    controls
        .apply(ControlsChange::ShowGrid(true))
        .expect("applies");
    assert_eq!(
        controls,
        Controls {
            fixture: Some("a.json".into()),
            device: Device::Phone,
            pace: ReadingPace::Fast,
            status_key: "rolling".into(),
            show_unavailable: true,
            show_grid: true,
            show_sam: false,
            tts_on: false,
            stt_on: false,
            audio: AudioPrefs::default(),
            transition: Transition::default(),
            zoom_limit: ZoomLimit::default(),
            maintain_aspect_16_9: false,
            stage_resolution: StageResolution::default(),
            frame_limit: FrameLimit::default(),
            plate: PlateTimer::default(),
        }
    );
}

#[test]
fn the_speech_switches_are_off_by_default_and_toggle() {
    let mut controls = Controls::default();
    assert!(!controls.tts_on && !controls.stt_on);
    controls.apply(ControlsChange::Tts(true)).expect("applies");
    assert!(controls.tts_on && !controls.stt_on);
    controls.apply(ControlsChange::Stt(true)).expect("applies");
    assert!(controls.tts_on && controls.stt_on);
    let wire = serde_json::to_value(ControlsChange::Tts(true)).expect("writes");
    assert_eq!(wire, serde_json::json!({"change": "tts", "value": true}));
}

#[test]
fn the_sam_layer_is_hidden_by_default_and_toggles() {
    let mut controls = Controls::default();
    assert!(!controls.show_sam);
    controls
        .apply(ControlsChange::ShowSam(true))
        .expect("applies");
    assert!(controls.show_sam);
    // A controls record written before the layer existed reads as hidden.
    let old: Controls = serde_json::from_str(concat!(
        r#"{"fixture":null,"device":"both","pace":"normal","status_key":"fixture","#,
        r#""show_unavailable":false,"show_grid":false}"#,
    ))
    .expect("reads");
    assert!(!old.show_sam);
}

#[test]
fn a_refused_change_leaves_the_controls_alone_and_says_what_is_allowed() {
    let mut controls = Controls::default();
    let error = controls
        .apply(ControlsChange::Status("sleepy".into()))
        .expect_err("refused");
    assert_eq!(error, ControlsError::UnknownStatus("sleepy".into()));
    assert!(error.to_string().contains("waiting_for"));
    assert_eq!(
        controls.apply(ControlsChange::Fixture(String::new())),
        Err(ControlsError::EmptyFixtureName)
    );
    assert_eq!(controls, Controls::default());
}

#[test]
fn the_fixtures_own_status_can_be_chosen_again() {
    let mut controls = Controls::default();
    controls
        .apply(ControlsChange::Status("rolling".into()))
        .expect("applies");
    controls
        .apply(ControlsChange::Status(FIXTURE_STATUS_KEY.into()))
        .expect("applies");
    assert_eq!(controls.status_for(&Status::Telling), Status::Telling);
}

#[test]
fn controls_with_an_unknown_key_are_refused_when_read() {
    assert!(serde_json::from_str::<Controls>(r#"{"fixture":null,"extra":1}"#).is_err());
}

#[test]
fn a_transition_defaults_to_a_short_fade_and_each_part_is_set_on_its_own() {
    let mut controls = Controls::default();
    assert_eq!(
        controls.transition,
        Transition {
            style: TransitionStyle::Fade,
            duration_ms: 700
        }
    );
    controls
        .apply(ControlsChange::TransitionStyle(TransitionStyle::Wipe))
        .expect("applies");
    controls
        .apply(ControlsChange::TransitionMs(1200))
        .expect("applies");
    assert_eq!(
        controls.transition,
        Transition {
            style: TransitionStyle::Wipe,
            duration_ms: 1200
        }
    );
}

#[test]
fn a_transition_may_be_instant_or_as_long_as_the_limit_and_no_longer() {
    let mut controls = Controls::default();
    assert!(controls.apply(ControlsChange::TransitionMs(0)).is_ok());
    assert!(
        controls
            .apply(ControlsChange::TransitionMs(MAXIMUM_TRANSITION_MS))
            .is_ok()
    );
    let before = controls.clone();
    let error = controls
        .apply(ControlsChange::TransitionMs(MAXIMUM_TRANSITION_MS + 1))
        .expect_err("refused");
    assert_eq!(
        error,
        ControlsError::TransitionTooLong(MAXIMUM_TRANSITION_MS + 1)
    );
    assert!(
        error
            .to_string()
            .contains(&MAXIMUM_TRANSITION_MS.to_string())
    );
    assert_eq!(controls, before);
}

#[test]
fn transition_styles_round_trip_by_key_and_by_json() {
    for style in [
        TransitionStyle::Cut,
        TransitionStyle::Fade,
        TransitionStyle::Wipe,
    ] {
        assert_eq!(TransitionStyle::from_key(style.key()), Some(style));
    }
    assert_eq!(TransitionStyle::from_key("spin"), None);
    let text = serde_json::to_string(&ControlsChange::TransitionStyle(TransitionStyle::Wipe))
        .expect("writes");
    assert_eq!(text, r#"{"change":"transition_style","value":"wipe"}"#);
    let old = concat!(
        r#"{"fixture":null,"device":"both","pace":"normal","status_key":"fixture","#,
        r#""show_unavailable":false,"show_grid":false}"#
    );
    assert_eq!(
        serde_json::from_str::<Controls>(old)
            .expect("an older controls text still reads")
            .transition,
        Transition::default()
    );
}

#[test]
fn the_keys_of_a_device_and_a_transition_style_are_their_serde_names() {
    assert_keys_are_serde_names(&Device::ALL, Device::key, Device::from_key);
    assert_keys_are_serde_names(
        &TransitionStyle::ALL,
        TransitionStyle::key,
        TransitionStyle::from_key,
    );
    assert_keys_are_serde_names(&ZoomLimit::ALL, ZoomLimit::key, ZoomLimit::from_key);
}

#[test]
fn the_zoom_limit_is_the_model_by_default_is_set_on_its_own_and_reads_from_older_records() {
    let mut controls = Controls::default();
    assert_eq!(controls.zoom_limit, ZoomLimit::Model);
    controls
        .apply(ControlsChange::ZoomLimit(ZoomLimit::Pixels))
        .expect("applies");
    assert_eq!(controls.zoom_limit, ZoomLimit::Pixels);
    assert_eq!(ZoomLimit::from_key("sharp"), None);
    let text =
        serde_json::to_string(&ControlsChange::ZoomLimit(ZoomLimit::Pixels)).expect("writes");
    assert_eq!(text, r#"{"change":"zoom_limit","value":"pixels"}"#);
    let old = concat!(
        r#"{"fixture":null,"device":"both","pace":"normal","status_key":"fixture","#,
        r#""show_unavailable":false,"show_grid":false}"#
    );
    assert_eq!(
        serde_json::from_str::<Controls>(old)
            .expect("reads")
            .zoom_limit,
        ZoomLimit::Model
    );
}

#[test]
fn a_change_reply_reads_the_controls_when_done_and_the_hosts_sentence_when_rejected() {
    let controls = ControlsReply {
        revision: 7,
        boot_id: "run".to_owned(),
        controls: Controls::default(),
        scene: Default::default(),
    };
    let done = serde_json::json!({"outcome": "done", "value": controls});
    let read: ControlsChangeReply = serde_json::from_value(done).expect("a done reply reads");
    assert_eq!(read.into_result(), Ok(controls));
    let rejected =
        r#"{"outcome":"rejected","error":{"error":"invalid_change","detail":"no"},"message":"no"}"#;
    let read: ControlsChangeReply = serde_json::from_str(rejected).expect("a refusal reads");
    assert_eq!(read.into_result(), Err("no".to_owned()));
    // The guard in front of every route refuses with the host's general reply.
    let guarded = r#"{"outcome":"rejected","error":{"error":"foreign_host"},"message":"not here"}"#;
    let read: ControlsChangeReply = serde_json::from_str(guarded).expect("a guard refusal reads");
    assert_eq!(read.into_result(), Err("not here".to_owned()));
}

#[test]
fn a_bare_controls_reply_is_not_a_change_reply() {
    let bare = serde_json::to_string(&ControlsReply {
        revision: 1,
        boot_id: String::new(),
        controls: Controls::default(),
        scene: Default::default(),
    })
    .expect("writes");
    assert!(serde_json::from_str::<ControlsChangeReply>(&bare).is_err());
}

#[test]
fn the_plate_timer_counts_down_to_the_next_scheduled_frame_and_says_the_last() {
    use crate::controls::{FrameMoment, FrameReason, PlateFrame};
    assert_eq!(PlateTimer::default().shown_text(0), "Plate: off");
    let mut plate = PlateTimer {
        running: true,
        every_ms: 60_000,
        due_at_ms: Some(102_000),
        making: false,
        in_flight: Vec::new(),
        last: None,
        missed: 0,
        room_shown_ms: None,
        now_ms: 60_000,
    };
    assert_eq!(plate.shown_text(0), "Plate in 0:42");
    assert_eq!(plate.shown_text(41_500), "Plate in 0:01");
    assert_eq!(plate.shown_text(42_000), "Plate in 0:00");
    assert_eq!(plate.shown_text(47_000), "Plate due 0:05 ago");
    plate.last = Some(PlateFrame {
        frame: "archive-2".to_owned(),
        reason: FrameReason::Schedule,
        moment: FrameMoment::Shown,
        at_ms: 25_000,
    });
    assert_eq!(
        plate.shown_text(0),
        "Plate in 0:42 \u{b7} last scheduled shown 0:35 ago"
    );
    plate.making = true;
    plate.missed = 2;
    assert_eq!(
        plate.shown_text(0),
        concat!(
            "Plate in 0:42 \u{b7} generating\u{2026} \u{b7} 2 missed \u{b7} ",
            "last scheduled shown 0:35 ago"
        )
    );
    plate.due_at_ms = None;
    assert!(plate.shown_text(0).starts_with("Plate: waiting"));
    plate.every_ms = 0;
    assert!(plate.shown_text(0).starts_with("Plate: no schedule"));
    let reply = ControlsReply {
        revision: 1,
        boot_id: String::new(),
        controls: Controls {
            plate: plate.clone(),
            ..Controls::default()
        },
        scene: crate::scene::SceneOverlay::default(),
    };
    assert_eq!(reply.at(90_000).controls.plate.now_ms, 90_000);
    for reason in [
        FrameReason::Line,
        FrameReason::Schedule,
        FrameReason::Inspection,
        FrameReason::Focus,
        FrameReason::Declared,
        FrameReason::Reveal,
        FrameReason::Walk,
    ] {
        assert_eq!(serde_json::json!(reason), serde_json::json!(reason.key()));
    }
    for moment in [
        FrameMoment::Started,
        FrameMoment::Shown,
        FrameMoment::Failed,
        FrameMoment::Dropped,
        FrameMoment::Ended,
    ] {
        assert_eq!(serde_json::json!(moment), serde_json::json!(moment.key()));
    }
}

mod plate_words {
    use crate::controls::{FrameMoment, FrameReason, PlateFrame, PlateTimer};
    fn running_plate(last: Option<(FrameReason, FrameMoment, u64)>) -> PlateTimer {
        PlateTimer {
            running: true,
            every_ms: 0,
            due_at_ms: None,
            making: false,
            in_flight: Vec::new(),
            last: last.map(|(reason, moment, at_ms)| PlateFrame {
                frame: "plates-1".to_owned(),
                reason,
                moment,
                at_ms,
            }),
            missed: 0,
            room_shown_ms: None,
            now_ms: 100_000,
        }
    }

    #[test]
    fn a_frame_being_made_counts_up_from_its_start_and_is_not_said_twice() {
        let mut plate = running_plate(Some((FrameReason::Declared, FrameMoment::Started, 62_000)));
        plate.making = true;
        assert_eq!(
            plate.shown_text(0),
            "Plate: no schedule \u{b7} generating (declared) 0:38"
        );
        assert_eq!(
            plate.shown_text(3_000),
            "Plate: no schedule \u{b7} generating (declared) 0:41"
        );
    }

    #[test]
    fn a_shown_or_failed_frame_ends_generating_and_resets_the_age_to_that_moment() {
        let mut plate = running_plate(Some((FrameReason::Declared, FrameMoment::Shown, 97_000)));
        plate.room_shown_ms = Some(97_000);
        assert_eq!(
            plate.shown_text(0),
            "Plate: no schedule \u{b7} last declared shown 0:03 ago"
        );
        plate.last = Some(PlateFrame {
            frame: "plates-2".to_owned(),
            reason: FrameReason::Declared,
            moment: FrameMoment::Failed,
            at_ms: 99_000,
        });
        assert_eq!(
            plate.shown_text(0),
            "Plate: no schedule \u{b7} room plate up 0:03 \u{b7} last declared failed 0:01 ago"
        );
    }

    #[test]
    fn an_insert_over_a_room_in_the_making_still_says_generating_and_the_insert() {
        let mut plate = running_plate(Some((FrameReason::Inspection, FrameMoment::Ended, 90_000)));
        plate.making = true;
        assert_eq!(
            plate.shown_text(0),
            concat!(
                "Plate: no schedule \u{b7} generating\u{2026} \u{b7} ",
                "last inspection insert ended 0:10 ago"
            )
        );
    }

    #[test]
    fn the_age_follows_the_pages_clock_between_replies() {
        let plate = running_plate(Some((FrameReason::Reveal, FrameMoment::Shown, 100_000)));
        assert_eq!(
            plate.shown_text(0),
            "Plate: no schedule \u{b7} last revealed picture shown 0:00 ago"
        );
        assert_eq!(
            plate.shown_text(72_000),
            "Plate: no schedule \u{b7} last revealed picture shown 1:12 ago"
        );
    }
}

#[test]
fn a_first_run_is_safe_nothing_that_spends_money_or_opens_a_microphone_is_on() {
    let controls = Controls::default();
    for switch in [Switch::Tts, Switch::Stt, Switch::Music] {
        assert!(!switch.is_on(&controls), "{} starts off", switch.words());
    }
    assert!(Switch::Sound.is_on(&controls), "sound is harmless");
    for switch in [
        Switch::Unavailable,
        Switch::Grid,
        Switch::Sam,
        Switch::Aspect16x9,
    ] {
        assert!(!switch.is_on(&controls), "{} starts off", switch.words());
    }
    assert_eq!(controls.audio.volume_percent, 80);
}

#[test]
fn a_click_on_each_switch_asks_for_the_other_way_round_and_a_second_click_asks_for_it_back() {
    for switch in Switch::ALL {
        let mut controls = Controls::default();
        let first_state = switch.is_on(&controls);
        let click = switch.toggled(&controls);
        controls.apply(click).expect("a click is a valid change");
        assert_eq!(switch.is_on(&controls), !first_state, "{}", switch.words());
        let again = switch.toggled(&controls);
        controls.apply(again).expect("the second click is valid");
        assert_eq!(switch.is_on(&controls), first_state, "{}", switch.words());
        assert_eq!(controls, Controls::default(), "{}", switch.words());
    }
}

#[test]
fn a_click_on_one_switch_changes_that_setting_and_no_other() {
    for switch in Switch::ALL {
        let mut controls = Controls::default();
        controls.apply(switch.toggled(&controls)).expect("applies");
        for other in Switch::ALL.into_iter().filter(|other| *other != switch) {
            assert_eq!(
                other.is_on(&controls),
                other.is_on(&Controls::default()),
                "clicking {} moved {}",
                switch.words(),
                other.words()
            );
        }
    }
}

#[test]
fn a_switch_is_found_by_its_key_and_its_key_is_unique() {
    for switch in Switch::ALL {
        assert_eq!(Switch::from_key(switch.key()), Some(switch));
    }
    let mut keys: Vec<_> = Switch::ALL.map(Switch::key).to_vec();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), Switch::ALL.len());
    assert_eq!(Switch::from_key("volume"), None);
}

#[test]
fn the_sound_music_and_volume_changes_are_written_and_read_as_a_change_and_a_value() {
    for (change, text) in [
        (
            ControlsChange::Sound(false),
            r#"{"change":"sound","value":false}"#,
        ),
        (
            ControlsChange::Music(true),
            r#"{"change":"music","value":true}"#,
        ),
        (
            ControlsChange::Volume(35),
            r#"{"change":"volume","value":35}"#,
        ),
    ] {
        assert_eq!(serde_json::to_string(&change).expect("writes"), text);
        assert_eq!(
            serde_json::from_str::<ControlsChange>(text).expect("reads"),
            change
        );
    }
}

#[test]
fn the_volume_slider_sets_the_master_volume_up_to_the_limit_and_no_higher() {
    let mut controls = Controls::default();
    controls.apply(ControlsChange::Volume(0)).expect("silent");
    assert_eq!(controls.audio.volume_percent, 0);
    controls
        .apply(ControlsChange::Volume(MAXIMUM_VOLUME_PERCENT))
        .expect("full");
    assert_eq!(controls.audio.volume_percent, MAXIMUM_VOLUME_PERCENT);
    let error = controls
        .apply(ControlsChange::Volume(MAXIMUM_VOLUME_PERCENT + 1))
        .expect_err("too loud");
    assert_eq!(
        error,
        ControlsError::VolumeTooHigh(MAXIMUM_VOLUME_PERCENT + 1)
    );
    assert_eq!(controls.audio.volume_percent, MAXIMUM_VOLUME_PERCENT);
    assert!(error.to_string().contains("0 to 100"));
}

#[test]
fn a_controls_record_written_before_the_sound_switches_reads_with_the_safe_defaults() {
    let old: Controls = serde_json::from_str(concat!(
        r#"{"fixture":null,"device":"both","pace":"normal","status_key":"fixture","#,
        r#""show_unavailable":false,"show_grid":false,"tts_on":false,"stt_on":false}"#,
    ))
    .expect("reads");
    assert_eq!(old.audio, AudioPrefs::default());
    assert!(!old.audio.music_on);
}

#[test]
fn stage_aspect_and_resolution_default_toggle_and_read_from_older_records() {
    let mut controls = Controls::default();
    assert!(!controls.maintain_aspect_16_9);
    assert_eq!(controls.stage_resolution, StageResolution::Hd1080);
    assert_eq!(StageResolution::Hd720.dimensions(), (1280, 720));
    assert_eq!(StageResolution::Hd1080.dimensions(), (1920, 1080));
    for res in StageResolution::ALL {
        assert_eq!(StageResolution::from_key(res.key()), Some(res));
        assert_eq!(res.key(), res.label());
    }
    assert_eq!(StageResolution::from_key("4k"), None);

    // Selecting a resolution enables 16:9 aspect framing in one click.
    controls
        .apply(ControlsChange::StageResolution(StageResolution::Hd720))
        .expect("applies");
    assert!(controls.maintain_aspect_16_9);
    assert_eq!(controls.stage_resolution, StageResolution::Hd720);

    // Toggling 16:9 off preserves the selected resolution while unlocking aspect framing.
    controls
        .apply(ControlsChange::MaintainAspect16x9(false))
        .expect("applies");
    assert!(!controls.maintain_aspect_16_9);
    assert_eq!(controls.stage_resolution, StageResolution::Hd720);

    let old = concat!(
        r#"{"fixture":null,"device":"both","pace":"normal","status_key":"fixture","#,
        r#""show_unavailable":false,"show_grid":false}"#
    );
    let parsed: Controls = serde_json::from_str(old).expect("reads");
    assert!(!parsed.maintain_aspect_16_9);
    assert_eq!(parsed.stage_resolution, StageResolution::Hd1080);
}

#[test]
fn playground_query_params_parse_all_controls_and_round_trip() {
    use crate::controls::{parse_controls_query, sync_controls_query};

    let query = concat!(
        "?scenario=battle_scene&view=tv&pace=fast&status=reconnecting",
        "&transition=cut&transition_ms=450&zoom=pixels",
        "&aspect=16%3A9&resolution=720p",
        "&grid=1&sam=true&unavailable=on&tts=1&stt=1&sound=0&music=1&volume=40",
        "&unknown=ignored&fixture=../escape"
    );
    let changes = parse_controls_query(query);
    let mut controls = Controls::default();
    for change in changes {
        controls.apply(change).expect("query change applies");
    }
    assert_eq!(controls.fixture.as_deref(), Some("battle_scene"));
    assert_eq!(controls.device, Device::Tv);
    assert_eq!(controls.pace, ReadingPace::Fast);
    assert_eq!(controls.status_key, "reconnecting");
    assert_eq!(controls.transition.style, TransitionStyle::Cut);
    assert_eq!(controls.transition.duration_ms, 450);
    assert_eq!(controls.zoom_limit, ZoomLimit::Pixels);
    assert!(controls.maintain_aspect_16_9);
    assert_eq!(controls.stage_resolution, StageResolution::Hd720);
    assert!(controls.show_grid);
    assert!(controls.show_sam);
    assert!(controls.show_unavailable);
    assert!(controls.tts_on);
    assert!(controls.stt_on);
    assert!(!controls.audio.sound_on);
    assert!(controls.audio.music_on);
    assert_eq!(controls.audio.volume_percent, 40);

    // Explicit aspect=false overrides StageResolution's auto-lock regardless of parameter order.
    let mut unlocked = Controls::default();
    for change in parse_controls_query("?aspect=false&res=720p") {
        unlocked.apply(change).expect("applies");
    }
    assert!(!unlocked.maintain_aspect_16_9);
    assert_eq!(unlocked.stage_resolution, StageResolution::Hd720);

    // Round-trip sync preserves unrelated params & hash while replacing old control aliases.
    let synced = sync_controls_query(
        "/playground",
        "?kit=2&scenario=old&view=phone&aspect_16_9=0",
        "#stage",
        &controls,
    );
    assert!(synced.starts_with("/playground?kit=2&"));
    assert!(synced.ends_with("#stage"));
    let query_part = synced.split_once('?').unwrap().1.split_once('#').unwrap().0;
    let mut reparsed = Controls::default();
    for change in parse_controls_query(query_part) {
        reparsed.apply(change).expect("round-trip applies");
    }
    assert_eq!(reparsed, controls);
}

#[test]
fn frame_limit_supports_24_30_60_and_off_in_controls_and_query_params() {
    let mut controls = Controls::default();
    assert_eq!(controls.frame_limit, FrameLimit::Fps30);
    for limit in FrameLimit::ALL {
        assert_eq!(FrameLimit::from_key(limit.key()), Some(limit));
        controls
            .apply(ControlsChange::FrameLimit(limit))
            .expect("applies");
        assert_eq!(controls.frame_limit, limit);
    }
    assert_eq!(FrameLimit::from_key("0"), Some(FrameLimit::Off));
    assert_eq!(FrameLimit::from_key("unlocked"), Some(FrameLimit::Off));
    assert_eq!(FrameLimit::from_key("45"), None);
    assert_eq!(FrameLimit::Off.battle_fps_param(), "0");
    assert_eq!(FrameLimit::Fps60.battle_fps_param(), "60");

    let mut parsed = Controls::default();
    for change in crate::controls::parse_controls_query("?fps=60") {
        parsed.apply(change).expect("applies");
    }
    assert_eq!(parsed.frame_limit, FrameLimit::Fps60);
    let url = crate::controls::sync_controls_query("/playground", "?fps=24", "", &parsed);
    assert!(url.contains("fps=60"), "{url}");
    assert!(!url.contains("fps=24"), "{url}");

    let mut off = Controls::default();
    for change in crate::controls::parse_controls_query("?frame_limit=off") {
        off.apply(change).expect("applies");
    }
    assert_eq!(off.frame_limit, FrameLimit::Off);
    let off_url = crate::controls::sync_controls_query("/playground", "", "", &off);
    assert!(off_url.contains("fps=off"), "{off_url}");
}
