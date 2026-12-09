//! The frame judge's settings and the checks on its answer; the watch's input, options and
//! schedule; the focus judgement and the frame timing lines.

use std::time::{Duration, Instant};

use serde_json::json;

use df_content::world_bible::Thing;
use df_providers::{
    FORGE_IMAGE_MAXIMUM_DESCRIPTION_CHARACTERS, FORGE_IMAGE_MAXIMUM_NEGATIVE_CHARACTERS,
};

use super::cli::{PersonaCommand, parse};
use super::converse::Speaker;
use super::fixtures::scripted_host;
use super::frame::{
    FrameAsk, FrameConfig, FrameError, FrameMoment, FrameReason, FrameReply, FrameRequest,
    FrameScheduleRequest, FrameTimingReply, FrameTimingRequest, PERSONA_FRAME,
    PERSONA_FRAME_SCHEDULE, PERSONA_FRAME_TIMING, items_in_view, parse_frame, read_frames,
};
use super::frame_watch::{
    FrameWatch, MAXIMUM_PARALLEL_FRAMES, WatchInput, needs_lead, painted_prompt, picture_target,
    single_schedule, slot_due, slots_due,
};
use super::plate::{
    InsertRequest, Painting, SharedScreen, claim_room, fit_pictures, insert_request,
    inventory_sheets, items_that_fit, make_insert, plate_request, reference_sheets,
    sheets_for_gains, with_sheets,
};
use super::story::StoryItem;
use super::story_items::thing_of;
use crate::imagegen::limits::{CODEX_MAXIMUM_PICTURES, MAXIMUM_PICTURES};
use crate::imagegen::model::PictureSize;
use crate::imagegen::{Aspect, BackendLimits, ThingReference};
use crate::locate::request::CharacterRequest;
use crate::movement::brief::BriefStyle;
use crate::world::{InventoryItem, PlaceItem};

fn speakers() -> Vec<Speaker> {
    vec![Speaker {
        id: "tavern_server".to_owned(),
        display_name: "Lena".to_owned(),
        job: "Server".to_owned(),
    }]
}

#[test]
fn the_shipped_frame_file_is_the_built_in_settings() {
    let shipped: FrameConfig = serde_json::from_str(include_str!(
        "../../../../assets/playground/persona/frames.json"
    ))
    .unwrap();
    assert_eq!(shipped, FrameConfig::default());
    let missing = std::path::Path::new("no/such/frames.json");
    assert_eq!(read_frames(missing).unwrap(), FrameConfig::default());
}

#[test]
fn an_answer_is_kept_only_with_listed_characters_and_kinds_and_a_percent_to_100() {
    let config = FrameConfig::default();
    let answer = |character: serde_json::Value, kind: &str, percent: u64| {
        json!({
            "changed_percent": percent,
            "changes": [{"character": character, "kind": kind, "now": "smiling at Kael"}],
            "next_picture": "Lena smiles at Kael across the bar.",
            "shot": "close-up",
            "inspected_item": null,
            "new_look": false
        })
    };
    let parsed = parse_frame(
        &answer(json!("tavern_server"), "expression", 30),
        &speakers(),
        &[],
        &config,
    )
    .unwrap();
    assert_eq!((parsed.changed_percent, parsed.changes.len()), (30, 1));
    assert_eq!(parsed.next_picture, "Lena smiles at Kael across the bar.");
    assert_eq!(parsed.shot.id, "close-up");
    let mut wrong_shot = answer(json!(null), "light", 5);
    wrong_shot["shot"] = json!("selfie");
    assert_eq!(
        parse_frame(&wrong_shot, &speakers(), &[], &config).err(),
        Some(FrameError::UnknownShot {
            shot: "selfie".to_owned()
        })
    );
    assert!(parse_frame(&answer(json!(null), "light", 5), &speakers(), &[], &config).is_ok());
    assert_eq!(
        parse_frame(
            &answer(json!("rina"), "expression", 30),
            &speakers(),
            &[],
            &config
        ),
        Err(FrameError::UnknownCharacter {
            id: "rina".to_owned()
        })
    );
    assert_eq!(
        parse_frame(&answer(json!(null), "smell", 30), &speakers(), &[], &config),
        Err(FrameError::UnknownKind {
            kind: "smell".to_owned()
        })
    );
    assert!(matches!(
        parse_frame(
            &answer(json!(null), "light", 101),
            &speakers(),
            &[],
            &config
        ),
        Err(FrameError::MalformedAnswer { .. })
    ));
}

#[test]
fn an_inspected_item_is_one_offered_here_or_null() {
    let config = FrameConfig::default();
    let items = [
        PlaceItem {
            id: "frostline_longsword".to_owned(),
            name: "Frostline longsword".to_owned(),
            tags: vec!["frost-runes".to_owned()],
            look: None,
            keeper: Some("weapon_seller".to_owned()),
            picture: None,
            lying: None,
        },
        PlaceItem {
            id: "well".to_owned(),
            name: "the old well".to_owned(),
            tags: Vec::new(),
            look: Some("mossy stones, a rope worn pale".to_owned()),
            keeper: None,
            picture: Some("well-closeup.png".to_owned()),
            lying: None,
        },
    ];
    let answer = |inspected: serde_json::Value| {
        json!({
            "changed_percent": 10,
            "changes": [],
            "next_picture": "The Frostline fills the frame, frost runes along the fuller.",
            "shot": "wide",
            "inspected_item": inspected,
            "new_look": true
        })
    };
    let parsed = parse_frame(
        &answer(json!("frostline_longsword")),
        &speakers(),
        &items,
        &config,
    )
    .unwrap();
    assert_eq!(
        parsed.inspected.map(|offered| offered.id).as_deref(),
        Some("frostline_longsword")
    );
    let kept_by_nobody = parse_frame(&answer(json!("well")), &speakers(), &items, &config).unwrap();
    assert_eq!(
        kept_by_nobody
            .inspected
            .map(|offered| (offered.id, offered.keeper)),
        Some(("well".to_owned(), None))
    );
    let nobody = parse_frame(&answer(json!(null)), &speakers(), &items, &config).unwrap();
    assert_eq!(nobody.inspected, None);
    assert_eq!(
        parse_frame(&answer(json!("teapot")), &speakers(), &items, &config),
        Err(FrameError::UnknownItem {
            id: "teapot".to_owned()
        })
    );
    assert_eq!(config.inspect_shot.as_deref(), Some("insert"));
    let mut chose_insert = answer(json!(null));
    chose_insert["shot"] = json!("insert");
    assert_eq!(
        parse_frame(&chose_insert, &speakers(), &items, &config),
        Err(FrameError::UnknownShot {
            shot: "insert".to_owned()
        }),
        "the insert is code's for an inspection, never the judge's choice"
    );
}

#[test]
fn a_request_asks_about_the_lines_unless_it_names_a_schedule_or_a_focus() {
    let request = |ask: serde_json::Value| {
        let mut body = json!({"picture": "A flooded scriptorium.", "lines": [], "speakers": []});
        if !ask.is_null() {
            body["ask"] = ask;
        }
        serde_json::from_value::<FrameRequest>(body)
    };
    assert_eq!(request(json!(null)).unwrap().ask, FrameAsk::Line {});
    assert_eq!(
        request(json!({"reason": "schedule"})).unwrap().ask,
        FrameAsk::Schedule {}
    );
    assert_eq!(
        request(json!({"reason": "focus", "look": "A notched wooden wheel."}))
            .unwrap()
            .ask,
        FrameAsk::Focus {
            look: "A notched wooden wheel.".to_owned()
        }
    );
    assert!(
        request(json!({"reason": "focus"})).is_err(),
        "a focus has a look"
    );
    assert!(request(json!({"reason": "schedule", "look": "x"})).is_err());
    assert!(request(json!({"reason": "whim"})).is_err());
}

#[test]
fn reason_and_moment_keys_are_their_serde_names() {
    for reason in [
        FrameReason::Line,
        FrameReason::Schedule,
        FrameReason::Inspection,
        FrameReason::Focus,
    ] {
        assert_eq!(json!(reason), json!(reason.key()));
    }
    for moment in [FrameMoment::Started, FrameMoment::Shown, FrameMoment::Ended] {
        assert_eq!(json!(moment), json!(moment.key()));
    }
    assert!(FrameReason::Focus.is_insert() && FrameReason::Inspection.is_insert());
    assert!(!FrameReason::Line.is_insert() && !FrameReason::Schedule.is_insert());
}

#[test]
fn the_schedule_s_slots_keep_their_cadence_and_a_late_tick_counts_every_slot_it_passed() {
    let began = Instant::now();
    let at = |seconds: u64| began + Duration::from_secs(seconds);
    let every = Duration::from_secs(30);
    assert_eq!(
        slots_due(began, every, 0, began),
        1,
        "slot 0 is due at once"
    );
    assert_eq!(slots_due(began, every, 1, at(29)), 0);
    assert_eq!(slots_due(began, every, 1, at(30)), 1);
    assert_eq!(
        slots_due(began, every, 2, at(95)),
        2,
        "slots 2 and 3 (60 s and 90 s) passed while the watch was busy"
    );
    assert_eq!(slots_due(began, every, 4, at(95)), 0);
    assert_eq!(
        slot_due(began, every, 4),
        at(120),
        "a slow frame never moves a slot"
    );
    assert_eq!(
        slots_due(began, Duration::ZERO, 0, at(3_600)),
        0,
        "every=0 makes none"
    );
    assert_eq!(
        slots_due(at(5), every, 0, began),
        1,
        "a clock before `began` is slot 0"
    );
}

#[test]
fn a_watch_line_is_a_speaker_and_a_line_or_a_focus_on_a_clue() {
    assert_eq!(
        WatchInput::parse("village_torchbearer | Look at this wheel."),
        WatchInput::Line {
            speaker: "village_torchbearer",
            line: "Look at this wheel.",
            chosen: None,
        }
    );
    assert_eq!(
        WatchInput::parse("@look garden_gate | danny | I step up to the gate."),
        WatchInput::Line {
            speaker: "danny",
            line: "I step up to the gate.",
            chosen: Some("garden_gate"),
        }
    );
    assert_eq!(
        WatchInput::parse("@look garden_gate | I step up."),
        WatchInput::Unreadable
    );
    // TODO(DEV-12): a frame request with chosen_item closes the judge's inspected_item to it or
    // null, and an item not offered here is refused as unknown_item.
    assert_eq!(
        WatchInput::parse("@focus A wooden wheel bears monkish signs.  "),
        WatchInput::Focus {
            item: None,
            text: "A wooden wheel bears monkish signs."
        }
    );
    // The id of the story's reference sheet of the thing comes before a bar.
    assert_eq!(
        WatchInput::parse("@focus brass_cipher_wheel | A brass wheel with a bright notch."),
        WatchInput::Focus {
            item: Some("brass_cipher_wheel"),
            text: "A brass wheel with a bright notch."
        }
    );
    for unreadable in [
        "@focus",
        "@focus   ",
        "no bar here",
        "@focusing on | it",
        "@focus  | words",
        "@focus wheel | ",
    ] {
        assert!(
            !matches!(WatchInput::parse(unreadable), WatchInput::Focus { .. }),
            "{unreadable}"
        );
    }
    assert_eq!(WatchInput::parse("@focus"), WatchInput::Unreadable);
    assert_eq!(WatchInput::parse("no bar here"), WatchInput::Unreadable);
}

#[test]
fn the_watch_reads_every_and_makes_frames_without_a_cap_unless_max_frames_is_given() {
    let watch = |text: &str| {
        let words: Vec<String> = text.split(' ').map(str::to_owned).collect();
        match parse(&words) {
            Ok(PersonaCommand::Watch(options)) => Ok(options),
            Ok(_) => panic!("{text} is a watch"),
            Err(error) => Err(error),
        }
    };
    let options = watch("watch frames=archive every=45").unwrap();
    assert_eq!(options.every, Some(Duration::from_secs(45)));
    assert_eq!(options.maximum_frames, u32::MAX);
    assert_eq!(options.parallel, MAXIMUM_PARALLEL_FRAMES);
    let options = watch("watch frames=archive max_frames=3 parallel=2").unwrap();
    assert_eq!(options.every, None, "the settings' every_seconds applies");
    assert_eq!(options.maximum_frames, 3);
    assert_eq!(options.parallel, 2);
    assert_eq!(
        watch("watch frames=archive every=0").unwrap().every,
        Some(Duration::ZERO)
    );
    for bad in [
        "watch frames=archive every=soon",
        "watch frames=archive every=3601",
        "watch every=45",
    ] {
        assert!(watch(bad).is_err(), "{bad} is refused");
    }
}

#[tokio::test]
async fn a_focus_is_an_insert_of_its_look_and_each_frame_moment_is_one_line() {
    use crate::dev_client::post_json;
    use crate::dev_http::DevReply;
    use crate::test_support::{STARTER_FILES, start};
    use crate::wire::EventsReply;
    let running = start(&STARTER_FILES).await;
    let port = running.port;
    let focus = json!({
        "picture": "A flooded scriptorium.",
        "lines": [],
        "speakers": speakers(),
        "ask": {"reason": "focus", "look": "A notched wooden wheel."}
    });
    let judged: FrameReply = post_json(port, PERSONA_FRAME, &focus).await.unwrap();
    let DevReply::Done { value } = judged else {
        panic!("a focus is judged without a model");
    };
    assert!(value.triggered && value.inspection);
    assert_eq!(value.shot, "insert");
    assert_eq!(value.next_picture, "A notched wooden wheel.");
    assert_eq!(value.inspecting, None);
    let mut empty = focus.clone();
    empty["ask"]["look"] = json!("  ");
    let refused: FrameReply = post_json(port, PERSONA_FRAME, &empty).await.unwrap();
    assert!(
        matches!(refused, DevReply::Rejected { .. }),
        "a focus has a look"
    );
    let timing = FrameTimingRequest {
        frame: "archive-2".to_owned(),
        moment: FrameMoment::Ended,
        reason: FrameReason::Focus,
        took_ms: 20_400,
        declared: None,
        revealed: None,
        dropped: None,
    };
    let timed: FrameTimingReply = post_json(port, PERSONA_FRAME_TIMING, &timing)
        .await
        .unwrap();
    assert!(matches!(timed, DevReply::Done { .. }));
    let odd = FrameTimingRequest {
        frame: "../x y".to_owned(),
        ..timing
    };
    let refused: FrameTimingReply = post_json(port, PERSONA_FRAME_TIMING, &odd).await.unwrap();
    assert!(matches!(refused, DevReply::Rejected { .. }));
    let events = crate::client::get(port, "/events.json").await.unwrap();
    let lines: Vec<String> = serde_json::from_str::<EventsReply>(&events.body)
        .unwrap()
        .events
        .into_iter()
        .map(|line| line.text)
        .filter(|text| text.starts_with("PERSONA "))
        .collect();
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("PERSONA frame_judged ")
                && line.contains(" shot=insert ")
                && line.contains(" reason=focus ")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line
            .starts_with("PERSONA frame_timing moment=ended frame=archive-2 reason=focus at_ms=")
            && line.ends_with(" took_ms=20400")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line == "PERSONA refused verb=frame_timing error=bad_request"),
        "{lines:?}"
    );
}

#[test]
fn a_settings_file_written_before_the_schedule_has_the_built_in_every() {
    let mut shipped: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../assets/playground/persona/frames.json"
    ))
    .unwrap();
    shipped["show"]
        .as_object_mut()
        .unwrap()
        .remove("every_seconds");
    let read: FrameConfig = serde_json::from_value(shipped).unwrap();
    assert_eq!(read, FrameConfig::default());
}

#[tokio::test]
async fn the_watch_s_schedule_and_moments_become_the_toolbar_s_plate_timer_and_the_gap_is_logged() {
    use crate::dev_client::post_json;
    use crate::dev_http::DevReply;
    use crate::test_support::{STARTER_FILES, start};
    use crate::wire::EventsReply;
    let running = start(&STARTER_FILES).await;
    let port = running.port;
    let plate = || running.state.playground().snapshot().controls.plate;
    assert!(!plate().running, "no watch, no timer");
    let schedule = FrameScheduleRequest {
        running: true,
        every_ms: 30_000,
        due_in_ms: Some(30_000),
        missed: 0,
    };
    let told: FrameTimingReply = post_json(port, PERSONA_FRAME_SCHEDULE, &schedule)
        .await
        .unwrap();
    assert!(matches!(told, DevReply::Done { .. }));
    let shown = plate();
    assert!(shown.running && shown.every_ms == 30_000 && shown.due_at_ms.is_some());
    let moment = |frame: &str, moment: FrameMoment| FrameTimingRequest {
        frame: frame.to_owned(),
        moment,
        reason: FrameReason::Schedule,
        took_ms: 0,
        declared: None,
        revealed: None,
        dropped: None,
    };
    for request in [
        moment("plates-1", FrameMoment::Started),
        moment("plates-1", FrameMoment::Shown),
        moment("plates-2", FrameMoment::Shown),
    ] {
        let timed: FrameTimingReply = post_json(port, PERSONA_FRAME_TIMING, &request)
            .await
            .unwrap();
        assert!(matches!(timed, DevReply::Done { .. }));
    }
    let shown = plate();
    assert!(!shown.making);
    assert_eq!(
        shown.last.map(|last| (last.frame, last.moment)),
        Some(("plates-2".to_owned(), FrameMoment::Shown))
    );
    let stop = FrameScheduleRequest {
        running: false,
        due_in_ms: None,
        missed: 1,
        ..schedule
    };
    let _: FrameTimingReply = post_json(port, PERSONA_FRAME_SCHEDULE, &stop)
        .await
        .unwrap();
    assert!(!plate().running && plate().missed == 1);
    let events = crate::client::get(port, "/events.json").await.unwrap();
    let lines: Vec<String> = serde_json::from_str::<EventsReply>(&events.body)
        .unwrap()
        .events
        .into_iter()
        .map(|line| line.text)
        .filter(|text| text.starts_with("PERSONA frame_"))
        .collect();
    let has = |start: &str, part: &str| {
        lines
            .iter()
            .any(|line| line.starts_with(start) && line.contains(part))
    };
    assert!(
        has(
            "PERSONA frame_schedule running=true every_ms=30000 due_at_ms=",
            " missed=0"
        ),
        "{lines:?}"
    );
    assert!(
        has(
            "PERSONA frame_timing moment=started frame=plates-1 reason=schedule",
            " due_at_ms="
        ),
        "{lines:?}"
    );
    assert!(
        has(
            "PERSONA frame_timing moment=shown frame=plates-2 reason=schedule",
            " gap_ms="
        ),
        "{lines:?}"
    );
    assert!(
        has(
            "PERSONA frame_schedule running=false",
            " due_at_ms=- missed=1"
        ),
        "{lines:?}"
    );
}

// The screen keeps the host's own clock (`std::time::Instant`), so the slot is a short real one.
#[tokio::test]
async fn room_plates_go_up_one_slot_apart_oldest_first_and_a_long_queue_gives_way() {
    let every = Duration::from_millis(300);
    let screen = SharedScreen::default();
    screen.lock().unwrap().room_every = every;
    assert!(
        claim_room(&screen, 1, false).await,
        "the first plate goes up at once"
    );
    let started = Instant::now();
    let claim_at = async |number| {
        let claimed = claim_room(&screen, number, false).await;
        (claimed, started.elapsed())
    };
    // Plates 2 and 3 are ready together: each takes a slot, the older first.
    let ((two, two_at), (three, three_at)) = tokio::join!(claim_at(2), claim_at(3));
    assert!(two && three, "plates ready together are both shown");
    assert!(
        two_at >= every && two_at < three_at && three_at >= every * 2,
        "one slot apart, the older first: {two_at:?}, {three_at:?}"
    );
    // With two newer ones waiting, the oldest of three gives way.
    let ((four, _), (five, _), (six, _)) = tokio::join!(claim_at(4), claim_at(5), claim_at(6));
    assert!(!four, "the oldest of three waiting gives way");
    assert!(five && six);
    // Once a plate cued by a line is up, an older one would step back past the change.
    assert!(claim_room(&screen, 8, true).await);
    assert!(!claim_room(&screen, 7, false).await);
    // A plate whose frame is dropped while it waits holds back no newer one.
    let dropped = tokio::time::timeout(every / 3, claim_room(&screen, 9, false)).await;
    assert!(dropped.is_err(), "it was still waiting for its slot");
    let started = Instant::now();
    assert!(claim_room(&screen, 10, false).await);
    assert!(
        started.elapsed() < every * 3,
        "the next plate takes the next slot: {:?}",
        started.elapsed()
    );
}

#[test]
fn a_room_frame_is_told_how_each_thing_in_sight_looks() {
    let wheel = StoryItem {
        id: "brass_cipher_wheel".to_owned(),
        name: "Brass cipher wheel".to_owned(),
        place: "scriptorium".to_owned(),
        look: "A flat brass disc with engraved signs and one bright notch.".to_owned(),
        evidence: Some("cipher_wheel".to_owned()),
        picture: None,
    };
    let prompt = with_sheets("The flooded room.".to_owned(), &[thing_of(wheel)]);
    assert!(prompt.starts_with("The flooded room. "));
    assert!(prompt.ends_with(
        "Brass cipher wheel: A flat brass disc with engraved signs and one bright notch."
    ));
    assert_eq!(with_sheets("The room.".to_owned(), &[]), "The room.");
}

/// A reference sheet of the drowned archive's scriptorium, as `persona story plot` wrote it, with
/// the close-up its first insert kept.
fn scriptorium_sheet(id: &str, name: &str, look: &str) -> Thing {
    thing_of(StoryItem {
        id: id.to_owned(),
        name: name.to_owned(),
        place: "scriptorium".to_owned(),
        look: look.to_owned(),
        evidence: None,
        picture: Some(format!("archive-scriptorium-{id}.png")),
    })
}

/// The Forge studio's limits, as its backend gives them.
fn forge_limits() -> BackendLimits {
    BackendLimits {
        maximum_text_characters: Some(FORGE_IMAGE_MAXIMUM_DESCRIPTION_CHARACTERS),
        maximum_negative_characters: Some(FORGE_IMAGE_MAXIMUM_NEGATIVE_CHARACTERS),
        maximum_pictures: MAXIMUM_PICTURES,
    }
}

/// The Codex image tool's limits, as its backend gives them.
fn codex_limits() -> BackendLimits {
    BackendLimits {
        maximum_pictures: CODEX_MAXIMUM_PICTURES,
        ..BackendLimits::REQUEST
    }
}

/// The five people of the drowned archive's scriptorium.
fn scriptorium_speakers() -> Vec<Speaker> {
    ["kael", "mira", "brann", "jory", "teren"]
        .map(|id| Speaker {
            id: id.to_owned(),
            display_name: id.to_owned(),
            job: "adventurer".to_owned(),
        })
        .to_vec()
}

#[test]
fn a_plate_attaches_people_first_then_the_things_close_ups_and_tells_the_rest_in_words() {
    let mut sheets = scriptorium_sheets();
    sheets[2].picture = None;
    let people: Vec<String> = (1..=5).map(|n| format!("ref-{n}.png")).collect();
    // Forge takes eight pictures: five people and both close-ups; the sheet without one is told.
    let fitted = fit_pictures(forge_limits().maximum_pictures, people.clone(), &sheets);
    assert_eq!(fitted.people, people);
    assert_eq!(
        fitted.things,
        [
            ThingReference {
                picture: "archive-scriptorium-ledger_leaves.png".to_owned(),
                shows: "Cut ledger leaves".to_owned(),
            },
            ThingReference {
                picture: "archive-scriptorium-brass_cipher_device.png".to_owned(),
                shows: "Old cipher wheel".to_owned(),
            },
        ]
    );
    assert_eq!(fitted.described, [sheets[2].clone()]);
    assert!(fitted.dropped.is_empty());
    let style = BriefStyle::default();
    let painting = Painting {
        prompt: "The scriptorium.",
        avoid: &style.avoid,
        sheets: &sheets,
    };
    let request = plate_request("archive-1", &painting, None, fitted);
    assert!(
        request
            .prompt
            .contains("Smeared catalogue: A small, water-swollen catalogue")
    );
    assert!(
        !request.prompt.contains("Old cipher wheel:"),
        "a close-up is not told"
    );
    // Codex takes five: the people fill them, so the close-ups are dropped and told in words.
    let fitted = fit_pictures(codex_limits().maximum_pictures, people.clone(), &sheets);
    assert_eq!(fitted.people, people);
    assert!(fitted.things.is_empty());
    assert_eq!(
        fitted.dropped,
        [
            "archive-scriptorium-ledger_leaves.png",
            "archive-scriptorium-brass_cipher_device.png"
        ]
    );
    assert_eq!(fitted.described.len(), 3);
    // The job says what it left out for want of room, so its audit line can.
    let request = plate_request("archive-2", &painting, None, fitted);
    assert_eq!(request.references, people);
    assert!(request.things.is_empty());
    assert_eq!(
        request.left_out,
        [
            "archive-scriptorium-ledger_leaves.png",
            "archive-scriptorium-brass_cipher_device.png"
        ]
    );
    // An edit's base takes one, and people beyond the room are dropped too.
    let fitted = fit_pictures(codex_limits().maximum_pictures - 1, people, &[]);
    assert_eq!(fitted.people.len(), 4);
    assert_eq!(fitted.dropped, ["ref-5.png"]);
}

#[test]
fn the_judge_s_target_is_the_room_the_backend_leaves_with_a_margin_and_a_floor() {
    assert_eq!(picture_target(4000, 2000), 1800);
    assert_eq!(picture_target(4000, 3900), 400, "never under the floor");
}

/// The drowned archive's scriptorium (`development/market-threads/drowned-archive.beats`, live
/// run 2026-11-09): its three things' sheets.
fn scriptorium_sheets() -> Vec<Thing> {
    vec![
        scriptorium_sheet(
            "ledger_leaves",
            "Cut ledger leaves",
            concat!(
                "Several pale parchment leaves remain caught in the swollen ledger binding. Their ",
                "exposed edges are cleanly cut by a knife, with a faint, dull blue strip of ",
                "sealing wax caught in the fold. The parchment is wet-darkened, buckled and ",
                "matte, with softened, uneven edges; any ink on the leaves is faded and blurred ",
                "beyond ",
                "legibility."
            ),
        ),
        scriptorium_sheet(
            "brass_cipher_device",
            "Old cipher wheel",
            concat!(
                "A palm-sized brass wheel, round and slightly thick, with a shallow central hub ",
                "and a narrow rim. Its dull brown-gold surface is darkened in the recesses and ",
                "rubbed brighter along the edge. Three shallow settings are worn smooth in the ",
                "metal, and a narrow notch on the rim is polished brighter than the surrounding ",
                "brass. Fine scratches and small patches of tarnish mark its face."
            ),
        ),
        scriptorium_sheet(
            "catalogue",
            "Smeared catalogue",
            concat!(
                "A small, water-swollen catalogue lies among the fallen shelf and black ",
                "floodwater in the ruined scriptorium. Its warped leaves are dull, damp-edged and ",
                "ragged, ",
                "with a smear of dark ink across one margin. Beneath the smear, the shelf mark's ",
                "final stroke hooks left. Nearby entries show faded, blurred lines of ink that ",
                "cannot be read. The cover and page edges are stained and worn; no other marks ",
                "stand out."
            ),
        ),
    ]
}

/// The scriptorium's room plate on Forge: the judge's target leaves the whole text within what
/// the studio takes, with the house look's bans as its negative prompt.
#[test]
fn a_typical_room_plate_fits_what_the_forge_studio_takes() {
    let scene = concat!(
        "A flooded monastery scriptorium deep underground lit by one torch, knee-deep black ",
        "water between wooden writing desks, a fallen shelf of swollen ledgers in the aisle, an ",
        "open ledger of pages written in faded brown ink, with cut parchment edges, a brass ",
        "cipher wheel and a smeared catalogue leaf under a candle stub on a desk: at the left the ",
        "tall blond bearded man of about thirty-five with shoulder-length wavy hair, in a shaggy ",
        "grey-brown fur mantle over a worn wool tunic and mail, a sword at his hip, the ",
        "dark-haired woman of about forty with a long face and black hair under a dark green ",
        "wool hood and cloak, a leather belt and satchel and the broad red-bearded man of about ",
        "thirty with curly red hair, in a heavy brown wool travelling cloak over a leather ",
        "jerkin wade in; in the middle the thin village youth of about sixteen with short ",
        "tousled light-brown hair and a narrow freckled face, in a patched brown wool tunic with ",
        "a rope belt holds up the torch; at the right the young woman of about twenty with a ",
        "single long brown braid and freckles, in a scuffed brown leather jerkin over a cream ",
        "linen shirt leans over the open ledger."
    );
    let sheets = scriptorium_sheets();
    let limits = forge_limits();
    let options =
        match parse(&["watch", "frames=archive-scriptorium", "edit=false"].map(str::to_owned)) {
            Ok(PersonaCommand::Watch(options)) => options,
            other => panic!("a watch: {other:?}"),
        };
    let watch = FrameWatch::new(options, &scriptorium_speakers(), "archive-scriptorium.png");
    let fixed = watch
        .fixed_characters(&limits, &sheets)
        .expect("a valid plate");
    let target = picture_target(FORGE_IMAGE_MAXIMUM_DESCRIPTION_CHARACTERS, fixed);
    // A picture of the scene at its target: the scene, made as long as the target.
    let at_target: String = scene.chars().cycle().take(target).collect();
    let style = BriefStyle::default();
    let wide = "a wide shot of the whole room, to show the crowd and where everyone is";
    let prompt = painted_prompt(&style, &at_target, wide);
    let painting = Painting {
        prompt: &prompt,
        avoid: &style.avoid,
        sheets: &sheets,
    };
    let people: Vec<String> = scriptorium_speakers()
        .iter()
        .map(|speaker| format!("ref-{}.png", speaker.id))
        .collect();
    let fitted = fit_pictures(limits.maximum_pictures, people, &sheets);
    assert_eq!(fitted.things.len(), 3, "every close-up is attached");
    let request = plate_request("archive-scriptorium-1", &painting, None, fitted)
        .checked()
        .expect("a valid plate request");
    let sent_length = request.sent_text(&limits).encode_utf16().count();
    assert!(
        sent_length <= FORGE_IMAGE_MAXIMUM_DESCRIPTION_CHARACTERS,
        "the text sent is {sent_length} characters"
    );
    let negative = request.negative_text(&limits).expect("the bans");
    assert!(negative.contains("readable text") && !request.sent_text(&limits).contains("HDR"));
    // On Codex the same plate keeps the bans in its text.
    assert!(
        request
            .sent_text(&codex_limits())
            .contains("Never show: painting")
    );
}

#[tokio::test]
async fn a_picture_over_its_target_is_asked_again_with_why_and_never_cut() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use df_ai::text::TextOutcome;
    use df_ai::text_fixture::ScriptedBackend;

    use crate::dev_client::post_json;
    use crate::dev_http::DevReply;
    use crate::test_support::{STARTER_FILES, start};
    use crate::text::{BackendChoice, TextRuntime};

    let running = start(&STARTER_FILES).await;
    let answer = |picture: &str| {
        json!({
            "changed_percent": 40, "changes": [], "next_picture": picture, "shot": "wide",
            "inspected_item": null, "new_look": false
        })
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let script = ScriptedBackend::new(
        [
            answer(&"x".repeat(120)),
            answer("The woman in grey lifts the lamp."),
        ]
        .into_iter()
        .map(TextOutcome::Answered),
        Arc::clone(&calls),
    )
    .recording(Arc::clone(&asked));
    let recorder = Arc::clone(&running.state);
    let text = TextRuntime::new(
        BackendChoice::Scripted(Arc::new(script), None),
        Arc::new(move |line| recorder.record_line(line)),
    );
    let app = super::frame::router_with(Arc::clone(&running.state), Arc::new(text));
    let listener = crate::server::bind(0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        // The server runs until the test's runtime stops; its end is the test's end.
        let _ = axum::serve(listener, app).await;
    });
    let request = FrameRequest {
        picture: "A flooded scriptorium.".to_owned(),
        lines: vec!["Lena: Look at this.".to_owned()],
        speakers: speakers(),
        gate_percent: None,
        model: None,
        last_shot: None,
        peak_percent: 0,
        last_inspected: None,
        chosen_item: None,
        count: None,
        ask: FrameAsk::Line {},
        picture_target_characters: Some(100),
    };
    let judged: FrameReply = post_json(port, PERSONA_FRAME, &request).await.unwrap();
    let DevReply::Done { value } = judged else {
        panic!("judged: {judged:?}");
    };
    assert_eq!(value.next_picture, "The woman in grey lifts the lamp.");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let asked = asked.lock().unwrap();
    assert_eq!(asked[0].facts["next_picture_target"], 100);
    let why = asked[1].facts["previous_refusal"]
        .as_str()
        .unwrap_or_default();
    assert!(
        why.contains("120 characters, over its target of 100"),
        "{why}"
    );
    let retried = running
        .state
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .any(|line| {
            line.text
                == "PERSONA frame_retried reason=picture_over_target characters=120 target=100"
        });
    assert!(retried);
}

/// Serves the frame route over a scripted model that gives `answers` in turn: the host, its port,
/// how many times the model was asked and the facts of each asking.
async fn frame_route_scripted(
    answers: Vec<serde_json::Value>,
) -> (
    crate::test_support::Running,
    u16,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
    std::sync::Arc<std::sync::Mutex<Vec<df_ai::text::TextRequest>>>,
) {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use df_ai::text::TextOutcome;
    use df_ai::text_fixture::ScriptedBackend;

    use crate::test_support::{STARTER_FILES, start};
    use crate::text::{BackendChoice, TextRuntime};

    let running = start(&STARTER_FILES).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let script = ScriptedBackend::new(
        answers.into_iter().map(TextOutcome::Answered),
        Arc::clone(&calls),
    )
    .recording(Arc::clone(&asked));
    let recorder = Arc::clone(&running.state);
    let text = TextRuntime::new(
        BackendChoice::Scripted(Arc::new(script), None),
        Arc::new(move |line| recorder.record_line(line)),
    );
    let app = super::frame::router_with(Arc::clone(&running.state), Arc::new(text));
    let listener = crate::server::bind(0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        // The server runs until the test's runtime stops; its end is the test's end.
        let _ = axum::serve(listener, app).await;
    });
    (running, port, calls, asked)
}

fn lamp_request() -> FrameRequest {
    FrameRequest {
        picture: "A flooded scriptorium.".to_owned(),
        lines: vec!["Lena: Look at this.".to_owned()],
        speakers: speakers(),
        gate_percent: None,
        model: None,
        last_shot: None,
        peak_percent: 0,
        last_inspected: None,
        chosen_item: None,
        count: None,
        ask: FrameAsk::Line {},
        picture_target_characters: None,
    }
}

fn smelly_answer(kind: &str) -> serde_json::Value {
    json!({
        "changed_percent": 40,
        "changes": [{"character": null, "kind": kind, "now": "a damp smell"}],
        "next_picture": "The woman in grey lifts the lamp.", "shot": "wide",
        "inspected_item": null, "new_look": false, "items_in_view": []
    })
}

fn logged(running: &crate::test_support::Running, text: &str) -> bool {
    running
        .state
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .any(|line| line.text == text)
}

#[tokio::test]
async fn a_refused_answer_is_logged_with_its_reason_and_asked_again_once_with_why() {
    use std::sync::atomic::Ordering;

    use crate::dev_client::post_json;
    use crate::dev_http::DevReply;

    let (running, port, calls, asked) =
        frame_route_scripted(vec![smelly_answer("smell"), smelly_answer("light")]).await;
    let judged: FrameReply = post_json(port, PERSONA_FRAME, &lamp_request())
        .await
        .unwrap();
    let DevReply::Done { value } = judged else {
        panic!("judged: {judged:?}");
    };
    assert_eq!(value.next_picture, "The woman in grey lifts the lamp.");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let asked = asked.lock().unwrap();
    assert!(asked[0].facts["previous_refusal"].is_null());
    assert_eq!(
        asked[1].facts["previous_refusal"],
        "'smell' is not a change kind"
    );
    assert!(logged(
        &running,
        "PERSONA frame_retried reason=unknown_kind detail='smell' is not a change kind"
    ));
}

/// Story play of 2026-12-06 asked the judge after every said line at a gate of 100 with nothing
/// offered to look at: six model calls a round whose answer could start no frame.
#[tokio::test]
async fn lines_that_could_start_no_frame_ask_no_model() {
    use std::sync::atomic::Ordering;

    use crate::dev_client::post_json;
    use crate::dev_http::DevReply;

    let (running, port, calls, _asked) = frame_route_scripted(vec![smelly_answer("light")]).await;
    let at_the_top = FrameRequest {
        gate_percent: Some(100),
        peak_percent: 30,
        ..lamp_request()
    };
    let judged: FrameReply = post_json(port, PERSONA_FRAME, &at_the_top).await.unwrap();
    let DevReply::Done { value } = judged else {
        panic!("judged: {judged:?}");
    };
    assert!(!value.triggered && !value.inspection, "{value:?}");
    assert_eq!((value.changed_percent, value.since_percent), (0, 30));
    assert_eq!(value.next_picture, "A flooded scriptorium.");
    assert_eq!(calls.load(Ordering::SeqCst), 0, "no model was asked");
    assert!(logged(
        &running,
        "PERSONA frame_not_judged reason=line gate=100 offered=0 cause=cannot_start"
    ));
    // Below the top of the gate a line can start a frame, and the schedule's frame always does.
    let below = FrameRequest {
        gate_percent: Some(99),
        ..lamp_request()
    };
    let judged: FrameReply = post_json(port, PERSONA_FRAME, &below).await.unwrap();
    assert!(matches!(judged, DevReply::Done { .. }), "{judged:?}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn an_answer_refused_twice_is_logged_and_refused_as_typed() {
    use std::sync::atomic::Ordering;

    use crate::dev_client::post_json;
    use crate::dev_http::DevReply;

    let (running, port, calls, _asked) = frame_route_scripted(vec![
        smelly_answer("smell"),
        smelly_answer("taste"),
        smelly_answer("light"),
    ])
    .await;
    let judged: FrameReply = post_json(port, PERSONA_FRAME, &lamp_request())
        .await
        .unwrap();
    assert!(matches!(judged, DevReply::Rejected { .. }), "{judged:?}");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "asked again once, no more");
    assert!(logged(
        &running,
        "PERSONA frame_refused reason=unknown_kind detail='taste' is not a change kind"
    ));
}

#[test]
fn the_items_a_picture_shows_are_closed_to_what_the_speakers_hold() {
    let config = FrameConfig::default();
    let entry = |schema: &serde_json::Value, field: &str| {
        schema["properties"]["items_in_view"]["items"]["properties"][field].clone()
    };
    let nothing = super::frame::frame_schema(&speakers(), &[], &Vec::new(), &config);
    assert!(entry(&nothing, "item").get("enum").is_none());
    let inventories = vec![(
        "tavern_server".to_owned(),
        vec![held("tray", "pewter tray"), held("lute", "lute")],
    )];
    let holding = super::frame::frame_schema(&speakers(), &[], &inventories, &config);
    assert_eq!(entry(&holding, "owner")["enum"], json!(["tavern_server"]));
    assert_eq!(entry(&holding, "item")["enum"], json!(["tray", "lute"]));
}

#[test]
fn room_frames_start_ahead_of_their_slots_to_cover_how_long_one_takes_to_make() {
    let every = Duration::from_secs(30);
    let slow = Some(Duration::from_secs(145));
    // Making one spans five slots: seven are kept in the making.
    assert!(needs_lead(6, slow, every, Duration::from_secs(15)));
    assert!(!needs_lead(7, slow, every, Duration::from_secs(15)));
    assert!(
        !needs_lead(2, slow, every, Duration::from_secs(10)),
        "half a slot between starts"
    );
    assert!(
        !needs_lead(0, None, every, Duration::from_secs(60)),
        "none before one is made"
    );
    assert!(
        !needs_lead(0, slow, Duration::ZERO, Duration::from_secs(60)),
        "no schedule"
    );
}

#[test]
fn a_watch_of_one_frame_at_a_time_starts_its_scheduled_frame_alone_and_a_slot_apart() {
    let every = Duration::from_secs(60);
    let long = Duration::from_secs(300);
    let started = single_schedule((1, false), true, every, every);
    assert_eq!(
        (started.start, started.owed, started.missed),
        (true, false, 0)
    );
    let busy = single_schedule((1, false), false, every, long);
    assert_eq!(
        (busy.start, busy.owed, busy.missed),
        (false, true, 0),
        "never while a room frame is being judged or made: the slot is owed"
    );
    let still_busy = single_schedule((1, true), false, every, long);
    assert_eq!(
        (still_busy.start, still_busy.owed, still_busy.missed),
        (false, true, 1),
        "a slot that comes while one is owed is missed"
    );
    let made_up = single_schedule((0, true), true, every, long);
    assert_eq!((made_up.start, made_up.owed), (true, false), "made up");
    let early = single_schedule((0, true), true, every, Duration::from_secs(59));
    assert!(
        !early.start && early.owed,
        "a whole slot after the last start"
    );
    assert!(
        !single_schedule((0, false), true, every, long).start,
        "only for a slot due or owed"
    );
    assert!(
        !single_schedule((1, false), true, Duration::ZERO, long).start,
        "no schedule"
    );
}

/// Twenty minutes of a watch that makes one room frame at a time, on a clock the test steps: a
/// judge that takes `judge` and a plate that takes `paint` to make, the tick every 250 ms. Gives
/// when each scheduled plate began to be judged and when it was done.
fn single_frame_day(judge: u64, paint: u64) -> Vec<(u64, u64)> {
    let every = Duration::from_secs(60);
    let tick = 250;
    let (mut owed, mut next_slot) = (false, 0_u64);
    // When the plate being judged or made is done, and when the last one started to be painted.
    let (mut busy_until, mut last_start) = (0_u64, None::<u64>);
    let mut plates = Vec::new();
    for now in (0..20 * 60 * 1000_u64).step_by(tick) {
        let slots: u64 = now / 60_000 + 1;
        let due = u32::try_from(slots.saturating_sub(next_slot)).expect("a few slots");
        next_slot += u64::from(due);
        let free = now >= busy_until;
        // As the watch counts it: since the last frame started, or its judge was asked while out.
        let since = if free {
            now - last_start.unwrap_or(0)
        } else {
            0
        };
        let slot = single_schedule((due, owed), free, every, Duration::from_millis(since));
        owed = slot.owed;
        if slot.start {
            last_start = Some(now + judge * 1000);
            busy_until = now + (judge + paint) * 1000;
            plates.push((now, busy_until));
        }
    }
    plates
}

#[test]
fn one_frame_at_a_time_paints_at_most_one_scheduled_plate_a_slot_and_never_two_at_once() {
    // The making times of live run 1: plates of 75 to 196 s, judges of 4 to 57 s.
    for (judge, paint) in [(4, 75), (57, 196), (5, 150), (2, 20)] {
        let plates = single_frame_day(judge, paint);
        assert!(plates.len() >= 4, "{judge}/{paint}: {plates:?}");
        assert_eq!(
            plates[0].0, 60_000,
            "the first a whole slot after the place's own plate"
        );
        for pair in plates.windows(2) {
            let ((asked, done), (next, _)) = (pair[0], pair[1]);
            assert!(
                next >= done,
                "{judge}/{paint}: started while one was made: {pair:?}"
            );
            assert!(
                next - asked >= 60_000,
                "{judge}/{paint}: two inside one slot: {pair:?}"
            );
        }
    }
    // Plates quicker than a slot come a slot after the one before started to be painted.
    let quick = single_frame_day(2, 20);
    assert!(
        quick.windows(2).all(|pair| pair[1].0 - pair[0].0 == 62_000),
        "{quick:?}"
    );
}

#[tokio::test]
async fn a_room_plate_is_drawn_after_the_reference_sheets_the_library_holds() {
    use crate::test_support::{STARTER_FILES, start};
    let running = start(&STARTER_FILES).await;
    running.write_asset("media/ref-warden.png", "a sheet");
    running.write_asset("media/ref-ferryman.png", "a sheet");
    let character = |name: &str| CharacterRequest {
        name: name.to_owned(),
        display_name: None,
        description: None,
        portrait: None,
    };
    let cast = [
        character("ferryman"),
        character("rival"),
        character("warden"),
    ];
    assert_eq!(
        reference_sheets(running.port, &cast)
            .await
            .expect("the library answers"),
        ["ref-ferryman.png", "ref-warden.png"],
        "in the cast's order, without the one who has no sheet"
    );
}

fn held(id: &str, name: &str) -> InventoryItem {
    InventoryItem {
        id: id.to_owned(),
        name: name.to_owned(),
        look: format!("the {name} as it looks"),
        usage: crate::world::ItemUse::Consumed,
        count: 1,
        price_cp: None,
        coin: None,
    }
}

#[tokio::test]
async fn an_inventory_item_without_a_sheet_is_told_in_words_and_its_sheet_is_asked_for() {
    use crate::test_support::{STARTER_FILES, start};
    let running = start(&STARTER_FILES).await;
    running.write_asset("media/item-danny-easel.png", "a sheet");
    let shown = [
        ("danny".to_owned(), held("easel", "folding easel")),
        ("danny".to_owned(), held("satchel", "leather satchel")),
    ];
    let made = inventory_sheets(running.port, &shown)
        .await
        .expect("the library answers");
    let pictures: Vec<Option<&str>> = made
        .sheets
        .iter()
        .map(|sheet| sheet.picture.as_deref())
        .collect();
    assert_eq!(pictures, [Some("item-danny-easel.png"), None]);
    let asked: Vec<&String> = made.requested.iter().chain(&made.not_requested).collect();
    assert_eq!(asked.len(), 1, "only the missing sheet is asked for");
    assert!(asked[0].starts_with("item-danny-satchel.png"));
    // The plate still goes ahead: the item without a sheet is told in its words.
    let fitted = fit_pictures(codex_limits().maximum_pictures, Vec::new(), &made.sheets);
    assert_eq!(fitted.things.len(), 1);
    assert_eq!(fitted.described[0].id, "satchel");
}

#[test]
fn inventory_sheets_fill_the_room_after_the_people_in_the_order_the_picture_shows_them() {
    let sheets: Vec<Thing> = ["easel", "satchel", "brushes", "hat"]
        .into_iter()
        .map(|id| Thing {
            id: id.to_owned(),
            name: id.to_owned(),
            look: format!("{id} up close"),
            picture: Some(format!("item-danny-{id}.png")),
        })
        .collect();
    let people = vec!["ref-danny.png".to_owned(), "ref-baker.png".to_owned()];
    let fitted = fit_pictures(codex_limits().maximum_pictures, people.clone(), &sheets);
    assert_eq!(fitted.people, people, "character sheets come first");
    let attached: Vec<&str> = fitted
        .things
        .iter()
        .map(|thing| thing.shows.as_str())
        .collect();
    assert_eq!(attached, ["easel", "satchel", "brushes"]);
    assert_eq!(fitted.dropped, ["item-danny-hat.png"]);
    assert_eq!(
        fitted.described[0].id, "hat",
        "what finds no room is told in words"
    );
}

#[test]
fn the_items_a_frame_shows_are_ones_its_speakers_hold() {
    let inventory_of = vec![(
        "tavern_server".to_owned(),
        vec![held("tray", "pewter tray")],
    )];
    let shows =
        |listed: serde_json::Value| items_in_view(&json!({"items_in_view": listed}), &inventory_of);
    let shown = shows(json!([{"owner": "tavern_server", "item": "tray"}])).unwrap();
    assert_eq!(shown[0].item.name, "pewter tray");
    assert_eq!(
        shows(json!([{"owner": "tavern_server", "item": "lute"}])),
        Err(FrameError::ItemNotHeld {
            owner: "tavern_server".to_owned(),
            item: "lute".to_owned()
        })
    );
    let twice = json!([
        {"owner": "tavern_server", "item": "tray"},
        {"owner": "tavern_server", "item": "tray"}
    ]);
    assert!(shows(twice).is_err());
    assert_eq!(items_in_view(&json!({}), &inventory_of), Ok(Vec::new()));
}

#[test]
fn a_thing_in_sight_studied_aloud_begins_a_look_though_the_judge_says_it_goes_on() {
    let config = FrameConfig::default();
    let items = [PlaceItem {
        id: "blue_door".to_owned(),
        name: "blue door".to_owned(),
        tags: Vec::new(),
        look: Some("worn blue paint over brown wood, an iron latch".to_owned()),
        keeper: None,
        picture: None,
        lying: None,
    }];
    let answer = json!({
        "changed_percent": 0, "changes": [], "next_picture": "The blue door fills the frame.",
        "shot": "wide", "inspected_item": "blue_door", "new_look": false
    });
    let parsed = parse_frame(&answer, &speakers(), &items, &config).unwrap();
    assert!(parsed.begins_look(None), "nothing was looked at before");
    assert!(parsed.begins_look(Some("well")), "another item was");
    assert!(
        !parsed.begins_look(Some("blue_door")),
        "the same item goes on when the judge says so"
    );
    let nobody = json!({
        "changed_percent": 0, "changes": [], "next_picture": "The lane.", "shot": "wide",
        "inspected_item": null, "new_look": true
    });
    let parsed = parse_frame(&nobody, &speakers(), &items, &config).unwrap();
    assert!(
        parsed.inspected.is_none(),
        "nothing named, so no look to begin"
    );
    assert!(
        super::frame::FRAME_INSTRUCTION.contains("with a look and no keeper"),
        "the judge is told what looking closely at a thing in sight is"
    );
}

/// The first live roam: a traveller said, at each place designed in play, a line about one thing
/// in sight there, and no close-up ever fired (`inspected=-` on 19 of 19 lines). The judge is
/// offered the designed place's things when the line is judged, and a look it names is cut to.
#[tokio::test]
async fn a_look_at_a_thing_in_sight_of_a_designed_place_cuts_to_an_insert() {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use df_ai::text::TextOutcome;
    use df_ai::text_fixture::ScriptedBackend;

    use crate::dev_client::post_json;
    use crate::dev_http::DevReply;
    use crate::test_support::{STARTER_FILES, start};
    use crate::text::{BackendChoice, TextRuntime};
    use crate::world::request::{PlaceSet, WorldReply};
    use crate::world::routes::path as world_path;

    let running = start(&STARTER_FILES).await;
    running.write_asset(
        "world/bible.json",
        &json!({"items": [], "places": [], "voice_packs": []}).to_string(),
    );
    let arrive = json!({"place": {
        "id": "roam-01", "name": "a cottage lane", "description": "Mood: quiet.",
        "things": [{"id": "blue_door", "name": "the blue door",
                    "look": "worn blue paint over brown wood, an iron latch"}]
    }});
    let arrived: WorldReply<PlaceSet> = post_json(running.port, world_path::WORLD_ARRIVE, &arrive)
        .await
        .unwrap();
    assert!(matches!(arrived, DevReply::Done { .. }), "{arrived:?}");

    let answer = |inspected: serde_json::Value, new_look: bool| {
        json!({
            "changed_percent": 0, "changes": [], "next_picture": "The blue door fills the frame.",
            "shot": "wide", "inspected_item": inspected, "new_look": new_look
        })
    };
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let script = ScriptedBackend::new(
        [
            answer(json!("blue_door"), false),
            answer(json!("blue_door"), false),
        ]
        .into_iter()
        .map(TextOutcome::Answered),
        Arc::new(AtomicUsize::new(0)),
    )
    .recording(Arc::clone(&asked));
    let recorder = Arc::clone(&running.state);
    let text = TextRuntime::new(
        BackendChoice::Scripted(Arc::new(script), None),
        Arc::new(move |line| recorder.record_line(line)),
    );
    let app = super::frame::router_with(Arc::clone(&running.state), Arc::new(text));
    let listener = crate::server::bind(0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        // The server runs until the test's runtime stops; its end is the test's end.
        let _ = axum::serve(listener, app).await;
    });
    let request = |last_inspected: Option<&str>| FrameRequest {
        picture: "A cottage lane; the blue door stands in plain sight.".to_owned(),
        lines: vec!["Danny: That blue door. The paint at the threshold is worn soft.".to_owned()],
        speakers: speakers(),
        gate_percent: Some(100),
        model: None,
        last_shot: None,
        peak_percent: 0,
        last_inspected: last_inspected.map(str::to_owned),
        chosen_item: None,
        count: None,
        ask: FrameAsk::Line {},
        picture_target_characters: None,
    };

    let first: FrameReply = post_json(port, PERSONA_FRAME, &request(None))
        .await
        .unwrap();
    let DevReply::Done { value } = first else {
        panic!("judged: {first:?}");
    };
    assert!(value.inspection && value.triggered, "{value:?}");
    assert_eq!(value.shot, "insert");
    assert_eq!(
        value.inspecting.map(|item| item.id).as_deref(),
        Some("blue_door")
    );
    let second: FrameReply = post_json(port, PERSONA_FRAME, &request(Some("blue_door")))
        .await
        .unwrap();
    let DevReply::Done { value } = second else {
        panic!("judged: {second:?}");
    };
    assert!(
        !value.inspection,
        "the same look goes on, and is not cut to twice"
    );

    let asked = asked.lock().unwrap();
    assert_eq!(asked[0].facts["items"][0]["id"], "blue_door");
    assert!(asked[0].facts["items"][0].get("keeper").is_none());
    assert_eq!(
        asked[0].output_schema["properties"]["inspected_item"]["enum"],
        json!(["blue_door", null])
    );
    let judged: Vec<String> = running
        .state
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|line| line.text)
        .filter(|text| text.starts_with("PERSONA frame_judged "))
        .collect();
    assert!(
        judged[0].contains(" offered=1 inspected=blue_door chosen=- inspection=true reason=line "),
        "{judged:?}"
    );
}

#[tokio::test]
async fn a_new_item_a_line_brought_in_has_its_sheet_asked_for_once() {
    use crate::test_support::{STARTER_FILES, start};
    use crate::world::InventoryApplied;
    use crate::world::inventory::request::SetRequest;
    use crate::world::inventory::routes::path;
    use crate::world::inventory::{ChangeKind, OwnerKind};
    let running = start(&STARTER_FILES).await;
    let items = vec![held("easel", "folding easel"), held("lapis", "blue lapis")];
    let request = SetRequest {
        owner: "danny".to_owned(),
        kind: OwnerKind::Character,
        items,
        operation: Some("test-set-danny".to_owned()),
    };
    let _: serde_json::Value =
        crate::dev_client::post_json(running.port, path::INVENTORY_SET, &request)
            .await
            .expect("the owner is set");
    running.write_asset("media/item-danny-easel.png", "a sheet");
    let taken = |item: &str, kind: ChangeKind, before: u64, after: u64| InventoryApplied {
        owner: "danny".to_owned(),
        item: item.to_owned(),
        kind,
        before,
        after,
        why: String::new(),
    };
    // Only a gain from none is a new item; a use, a count that grows, and a sheet held are not.
    let nothing = [
        taken("lapis", ChangeKind::Consume, 2, 1),
        taken("lapis", ChangeKind::Add, 1, 2),
        taken("easel", ChangeKind::Add, 0, 1),
    ];
    assert!(
        sheets_for_gains(running.port, "danny", &nothing)
            .await
            .is_empty()
    );
    let lines = sheets_for_gains(
        running.port,
        "danny",
        &[taken("lapis", ChangeKind::Add, 0, 2)],
    )
    .await;
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].starts_with("sheet item-danny-lapis.png"),
        "the missing sheet is asked for: {lines:?}"
    );
}

#[test]
fn the_items_a_picture_shows_are_capped_to_the_room_after_the_people_in_the_design_order() {
    let items = || {
        [
            "satchel",
            "brushes",
            "sketchbook",
            "boards",
            "charcoal",
            "rags",
        ]
        .map(str::to_owned)
    };
    let fit = |limits: &BackendLimits, taken: usize, edits: bool| {
        items_that_fit(limits, taken, edits, items().to_vec())
    };
    // Codex takes five pictures: two people leave three, kept in the order the design listed them.
    assert_eq!(
        fit(&codex_limits(), 2, false),
        ["satchel", "brushes", "sketchbook"]
    );
    // An edit's base takes one of the room too.
    assert_eq!(fit(&codex_limits(), 2, true), ["satchel", "brushes"]);
    // Forge takes eight: all six fit beside two people, and four beside three people and a base.
    assert_eq!(fit(&forge_limits(), 2, false).len(), 6);
    assert_eq!(
        fit(&forge_limits(), 3, true),
        ["satchel", "brushes", "sketchbook", "boards"]
    );
    // The people come first: with the room full, or more people than room, no item is taken.
    assert!(fit(&codex_limits(), 5, false).is_empty());
    assert!(fit(&codex_limits(), 9, true).is_empty());
}

/// Roam run 2: every insert was an edit of the room plate (so three of six kept the person
/// standing in the wide shot) and carried the room's lower-third band. An insert is painted anew:
/// no base, no reference, no thing's picture, and the shape the backend makes.
#[test]
fn an_insert_is_painted_anew_with_no_base_and_no_reference_in_the_shape_the_backend_makes() {
    let style = BriefStyle::default();
    let painting = Painting {
        prompt: "The iron latch fills the picture.",
        avoid: &style.avoid,
        sheets: &[],
    };
    let square = PictureSize::new(512, 512).expect("a size");
    let request = insert_request("roam-06-look-1", &painting, Some(square));
    assert_eq!(request.base, None);
    assert!(request.references.is_empty() && request.things.is_empty());
    assert_eq!(request.aspect, Some(Aspect::new(1, 1).expect("a shape")));
    let checked = request.checked().expect("a valid request");
    assert_eq!(checked.base(), None);
    assert_eq!(checked.aspect().requested_size(), (1672, 1672));
    // A backend with no size set makes the purpose's own wide shape.
    let wide = insert_request("roam-06-look-2", &painting, None);
    assert_eq!(wide.aspect, None);
    assert_eq!(
        wide.checked().expect("valid").aspect(),
        Aspect::WIDE,
        "the wide shape the screen has"
    );
}

/// A second look at the same item shows the close-up its sheet kept and makes no picture.
#[tokio::test]
async fn a_second_look_shows_the_kept_close_up_and_makes_none() {
    let host = scripted_host(Vec::new()).await;
    host.running
        .write_asset("media/archive-ledger.png", "archive-ledger.png");
    let request = InsertRequest {
        name: "roam-06-look-2",
        prompt: "The ledger fills the picture.",
        avoid: &[],
        drawn: Some("archive-ledger.png"),
        room: "plate.png",
        caption: None,
        caption_title: None,
        hold: Duration::ZERO,
    };
    let (summary, picture, _) = make_insert(host.running.port, &SharedScreen::default(), request)
        .await
        .expect("the kept picture is shown");
    assert_eq!(picture, "archive-ledger.png");
    assert!(summary.contains("its sheet's picture"), "{summary}");
    assert!(
        host.lines_starting_with("IMAGEGEN requested").is_empty(),
        "no picture was asked for"
    );
}

#[tokio::test]
async fn a_count_asks_the_judge_to_count_in_the_picture_itself() {
    use crate::dev_client::post_json;
    use crate::dev_http::DevReply;

    let mut answer = smelly_answer("light");
    answer["pieces_shown"] = json!(5);
    let (running, port, _calls, asked) = frame_route_scripted(vec![answer]).await;
    running.write_asset("media/show-plate.png", "png bytes");
    let request = FrameRequest {
        count: Some(super::frame::PieceCount {
            picture: "show-plate.png".to_owned(),
            what: "paintings set out".to_owned(),
        }),
        ..lamp_request()
    };
    let judged: FrameReply = post_json(port, PERSONA_FRAME, &request).await.unwrap();
    let DevReply::Done { value } = judged else {
        panic!("judged: {judged:?}");
    };
    assert_eq!(value.pieces_shown, Some(5));
    let asked = asked.lock().unwrap();
    assert_eq!(asked[0].images.len(), 1, "the picture counted is attached");
    assert_eq!(asked[0].facts["count"]["what"], "paintings set out");
    assert!(
        asked[0].output_schema["required"]
            .as_array()
            .is_some_and(|required| required.contains(&json!("pieces_shown")))
    );
    assert!(logged(
        &running,
        "PERSONA frame_counted picture=show-plate.png pieces_shown=5"
    ));
}

#[tokio::test]
async fn scene_update_timer_defaults_to_60s_and_is_runtime_adjustable() {
    use crate::dev_client::{get_json, post_json};
    use crate::dev_http::DevReply;
    use crate::persona::frame::{
        FrameEveryReply, FrameEveryRequest, PERSONA_FRAME_EVERY, ShowSettings,
    };
    use crate::test_support::{STARTER_FILES, start};

    assert_eq!(ShowSettings::default().every_seconds, 60);
    let running = start(&STARTER_FILES).await;
    let port = running.port;

    let initial: FrameEveryReply = get_json(port, PERSONA_FRAME_EVERY).await.unwrap();
    let DevReply::Done { value: initial } = initial else {
        panic!("expected initial state, got {initial:?}");
    };
    assert_eq!(initial.default_every_seconds, 60);
    assert_eq!(initial.override_every_ms, None);

    let updated: FrameEveryReply = post_json(
        port,
        PERSONA_FRAME_EVERY,
        &FrameEveryRequest {
            every_seconds: Some(45),
        },
    )
    .await
    .unwrap();
    let DevReply::Done { value: updated } = updated else {
        panic!("expected updated state, got {updated:?}");
    };
    assert_eq!(updated.override_every_ms, Some(45_000));
    assert_eq!(updated.effective_every_ms, 45_000);

    let paused: FrameEveryReply = post_json(
        port,
        PERSONA_FRAME_EVERY,
        &FrameEveryRequest {
            every_seconds: Some(0),
        },
    )
    .await
    .unwrap();
    let DevReply::Done { value: paused } = paused else {
        panic!("expected paused state, got {paused:?}");
    };
    assert_eq!(paused.override_every_ms, Some(0));
    assert_eq!(paused.effective_every_ms, 0);

    let reset: FrameEveryReply = post_json(
        port,
        PERSONA_FRAME_EVERY,
        &FrameEveryRequest {
            every_seconds: None,
        },
    )
    .await
    .unwrap();
    let DevReply::Done { value: reset } = reset else {
        panic!("expected reset state, got {reset:?}");
    };
    assert_eq!(reset.override_every_ms, None);
    assert!(logged(
        &running,
        "PERSONA frame_every override_ms=45000 effective_ms=45000"
    ));
}
