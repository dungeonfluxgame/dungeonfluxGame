use df_anim::{
    AnimError, AnimKind, BodyProportions, CombatGroup, CombatMove, LocomotionStyle, MotionMove,
    SynthRequest, synthesize,
};
use df_rig::{Rig, RigProfile, StandardBone, StandardClip, StandardPose, Vec3, WeaponClass};
use serde_json::{Value, json};

use crate::cli::{load_rig, run_cli};
use crate::duel::render_duel;
use crate::render::render;
use crate::scenarios::{SCENARIOS, layer, ragdoll_spec, scenario};
use crate::spec::{
    DuelSpec, FrameSpec, MotionSpec, PreviewRequest, RagdollModeSpec, RagdollSpec, StartPoseSpec,
    StdinRequest, TerrainSpec, default_fps, default_height, parse_request, parse_stdin,
};

const MOTIONS_INDEX: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/battle/models/motions.json"
);

fn models() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models")
}

fn maren() -> (Rig, RigProfile) {
    let glb = models().join("maren/maren-rigged.glb");
    let skeletons = models().join("skeletons.json");
    load_rig(glb.to_str().unwrap(), skeletons.to_str().unwrap(), "mixamo").unwrap()
}

/// The output's frames read back as a df-rig standard clip.
fn frames_as_clip(output: &Value) -> StandardClip {
    let record = json!({
        "format": df_rig::CLIP_FORMAT,
        "id": "check",
        "frame_s": 1.0 / output["fps"].as_f64().unwrap(),
        "bones": StandardBone::ALL.map(|bone| bone.key()),
        "frames": output["frames"],
    });
    StandardClip::from_json(record.to_string().as_bytes()).expect("valid frames")
}

/// Asserts that no standard bone turns more than `limit_deg` between consecutive frames.
fn assert_max_bone_turn_deg(clip: &StandardClip, limit_deg: f32, context: &str) {
    for (frame, pair) in clip.poses().windows(2).enumerate() {
        for bone in StandardBone::ALL {
            let turned_deg = pair[0]
                .rotation(bone)
                .angle_to(pair[1].rotation(bone))
                .to_degrees();
            assert!(
                turned_deg <= limit_deg,
                "{context}: {bone:?} turns {turned_deg} degrees at frame {frame}"
            );
        }
    }
}

#[test]
fn every_scenario_round_trips_through_json_and_renders_valid_frames() {
    let rig = maren();
    for name in SCENARIOS {
        let request = scenario(name).unwrap();
        let text = serde_json::to_string(&request).unwrap();
        let parsed = parse_request(&text).unwrap();
        assert_eq!(parsed, request, "{name} survives JSON");
        let output = render(&parsed, Some(&rig)).unwrap();
        let frames = output["frames"].as_array().unwrap();
        let expected = (request.duration_s * request.fps).round() as usize + 1;
        assert_eq!(frames.len(), expected, "{name}");
        for frame in frames {
            assert_eq!(frame["rotations"].as_array().unwrap().len(), 22, "{name}");
            assert_eq!(frame["hips_travel"].as_array().unwrap().len(), 3, "{name}");
        }
        let clip = frames_as_clip(&output);
        assert!(clip.duration_s() > 0.0, "{name}");
        let grounded = output["world_grounded"].as_bool().unwrap();
        assert_eq!(
            grounded,
            request.walk.is_some() || request.ragdoll.is_some()
        );
        assert_eq!(output["hold"].as_bool().unwrap(), request.hold);
    }
}

#[test]
fn ragdoll_modes_and_terrain_reach_the_output() {
    let collapse = render(&scenario("ragdoll_collapse").unwrap(), None).unwrap();
    assert_eq!(collapse["backend"], "Rapier3D");
    let frames = collapse["frames"].as_array().unwrap();
    let height = |frame: &Value| frame["hips_travel"][1].as_f64().unwrap();
    assert!(height(frames.last().unwrap()) < height(&frames[0]) - 0.4);

    let stairs = render(&scenario("climb_stairs").unwrap(), Some(&maren())).unwrap();
    assert_eq!(stairs["terrain"], "stairs");
    let frames = stairs["frames"].as_array().unwrap();
    assert!(
        height(frames.last().unwrap()) > height(&frames[0]) + 0.5,
        "climbs"
    );

    let request = r#"{
        "label": "custom",
        "duration_s": 1.0,
        "terrain": {"kind": "ramp", "slope_deg": 25.0},
        "layers": [{"name": "guard", "motion": {"kind": "idle_guard"}}],
        "ragdoll": {"backend": "xpbd", "ragdoll_mode": "knockback", "start_s": 0.2,
                    "impulse_ns": [0.0, 0.0, -90.0]}
    }"#;
    let output = render(&parse_request(request).unwrap(), None).unwrap();
    assert_eq!(output["backend"], "XPBD");
    assert_eq!(output["terrain"], "ramp25");
}

#[test]
fn a_start_pose_ragdoll_begins_on_that_pose_and_flies_with_the_impulse() {
    let frame = |travel_z: f32| FrameSpec {
        rotations: StandardBone::ALL.map(|_| [0.0, 0.0, 0.0, 1.0]).to_vec(),
        hips_travel: [0.0, 0.0, travel_z],
    };
    let request = PreviewRequest {
        label: "hit from north".to_owned(),
        summary: String::new(),
        fps: default_fps(),
        duration_s: 1.0,
        height_m: default_height(),
        hip_height_m: None,
        terrain: TerrainSpec::Flat,
        layers: Vec::new(),
        clip: None,
        start_pose: Some(StartPoseSpec {
            current: frame(0.0),
            previous: Some(frame(0.0)),
            previous_s: 0.1,
        }),
        walk: None,
        machine: None,
        paces: None,
        ragdoll: Some(RagdollSpec {
            start_s: 0.0,
            impulse_ns: [0.0, 15.0, -140.0],
            ..ragdoll_spec(RagdollModeSpec::Knockback)
        }),
        hold: true,
    };
    let output = render(&request, None).unwrap();
    let frames = output["frames"].as_array().unwrap();
    let hips_z = |frame: &Value| frame["hips_travel"][2].as_f64().unwrap();
    assert!(hips_z(&frames[0]).abs() < 0.05, "starts on the given pose");
    assert!(
        hips_z(frames.last().unwrap()) < hips_z(&frames[0]) - 0.3,
        "thrown along the impulse"
    );

    let both = PreviewRequest {
        layers: vec![layer("guard", MotionSpec::IdleGuard)],
        ..request.clone()
    };
    assert!(render(&both, None).is_err(), "start_pose replaces layers");
    let mut wrong = request;
    wrong.start_pose.as_mut().unwrap().current.rotations.pop();
    assert!(render(&wrong, None).is_err(), "22 rotations");
}

/// A machine request over the combat catalog, with the synthesizer's walk and sprint.
fn combat_request(combat: Value, script: Value) -> PreviewRequest {
    let gait = |style| {
        let clip = synthesize(&SynthRequest::new(AnimKind::Locomotion(style)))
            .expect("the gait synthesizes")
            .clip;
        serde_json::from_str::<Value>(&clip.to_json()).expect("a clip record")
    };
    let request = json!({
        "label": "combat",
        "duration_s": 12.0,
        "fps": 30.0,
        "machine": {
            "gaits": [gait(LocomotionStyle::Walk), gait(LocomotionStyle::Sprint)],
            "combat": combat,
            "script": script,
        },
    });
    parse_request(&request.to_string()).expect("a valid request")
}

#[test]
fn a_database_machine_stands_travels_and_plays_by_the_built_database() {
    let request = |weapon_class: Value, script: Value| {
        let request = json!({
            "label": "database",
            "duration_s": 9.0,
            "fps": 30.0,
            "machine": {
                "database": { "index": MOTIONS_INDEX, "weapon_class": weapon_class },
                "script": script,
            },
        });
        parse_request(&request.to_string()).expect("a valid request")
    };
    let strike = json!({ "move": "strike", "direction": "right_to_left" });
    let played = request(
        json!("two_handed_blade"),
        json!([
            { "t_s": 0.5, "motion": strike },
            { "t_s": 4.0, "travel": "run" },
            { "t_s": 5.5, "motion": strike },
            { "t_s": 8.5, "travel": "stand" },
        ]),
    );
    let output = render(&played, None).unwrap();
    let track = output["machine_track"].as_array().unwrap();
    let asked: Vec<&Value> = track
        .iter()
        .filter(|step| step["asked"] == "strike_right_to_left")
        .collect();
    assert_eq!(asked.len(), 2, "{track:?}");
    for step in &asked {
        assert_eq!(step["outcome"], "started");
        assert_eq!(step["group"], "attack");
    }
    // A strike at a stand takes the whole body; over the run it is the overlay form,
    // and the legs keep running under it.
    assert_eq!(
        (&asked[0]["fit"], &asked[1]["fit"]),
        (&json!("whole_body"), &json!("overlay"))
    );
    let shown = |travel: &str| {
        track
            .iter()
            .any(|step| step["action"] == "strike_right_to_left" && step["travel"] == travel)
    };
    assert!(shown("stand") && shown("run"), "{track:?}");

    // A stance or gaits given beside the database stand in for the database's own,
    // and its moves still play by key (the viewer's `db:<class>` requests).
    let record = |clip: &StandardClip| {
        serde_json::from_str::<Value>(&clip.to_json()).expect("a clip record")
    };
    let still = StandardClip::from_poses("still", 1.0 / 30.0, vec![StandardPose::REST; 4], None)
        .expect("a still clip");
    let walk = synthesize(&SynthRequest::new(AnimKind::Locomotion(
        LocomotionStyle::Walk,
    )))
    .expect("the gait synthesizes")
    .clip;
    let script = json!([
        { "t_s": 0.5, "motion": strike },
        { "t_s": 4.0, "travel": "walk" },
    ]);
    for (stand, gaits) in [
        (record(&still), json!([])),
        (Value::Null, json!([record(&walk)])),
        (record(&still), json!([record(&walk)])),
    ] {
        let own_stand = !stand.is_null();
        let given = json!({
            "label": "database with its own stance and gaits",
            "duration_s": 6.0,
            "fps": 30.0,
            "machine": {
                "stand": stand,
                "gaits": gaits,
                "database": { "index": MOTIONS_INDEX, "weapon_class": "two_handed_blade" },
                "script": script,
            },
        });
        let given = parse_request(&given.to_string()).expect("a valid request");
        let output = render(&given, None).unwrap();
        let track = output["machine_track"].as_array().unwrap();
        let started =
            |step: &&Value| step["asked"] == "strike_right_to_left" && step["outcome"] == "started";
        assert!(track.iter().any(|step| started(&step)), "{track:?}");
        assert!(
            track.iter().any(|step| step["travel"] == "walk"),
            "{track:?}"
        );
        let rendered = frames_as_clip(&output);
        let rests = rendered.poses()[0] == StandardPose::REST;
        assert_eq!(rests, own_stand, "the stance given is stood in");
    }

    let refused = |weapon_class: Value, script: Value| {
        render(&request(weapon_class, script), None).expect_err("the request is refused")
    };
    let unknown = refused(json!("bow"), json!([{ "t_s": 0.5, "motion": strike }]));
    assert!(unknown.contains("no strike_right_to_left"), "{unknown}");
    let cue = json!([{ "t_s": 0.5, "motion": { "move": "pirouette" } }]);
    assert!(refused(Value::Null, cue).contains("unknown motion"));
    assert!(refused(json!("spoon"), json!([])).contains("unknown weapon class"));
    let without = json!({
        "label": "no database",
        "duration_s": 1.0,
        "fps": 30.0,
        "machine": { "script": [{ "t_s": 0.5, "motion": strike }] },
    });
    let without = parse_request(&without.to_string()).expect("a valid request");
    assert!(render(&without, None).is_err(), "a motion needs a database");
}

/// A cue plays a dance, a taunt or a spell by its key, in the take it asks for; a
/// dance asked to loop goes round until a later cue lets it go; and the figure is
/// back in its guard after each, no bone turning over 40 degrees in a frame.
#[test]
fn a_database_machine_dances_taunts_and_casts_in_the_take_asked() {
    let request = |script: Value| {
        let request = json!({
            "label": "emotes",
            "duration_s": 30.0,
            "fps": 30.0,
            "machine": {
                "database": { "index": MOTIONS_INDEX, "weapon_class": "wand" },
                "script": script,
            },
        });
        parse_request(&request.to_string()).expect("a valid request")
    };
    let played = request(json!([
        { "t_s": 0.5, "motion": { "move": "dance_stomping_jig", "loop": true } },
        { "t_s": 9.0, "release_hold": true },
        { "t_s": 11.0, "motion": { "move": "taunt_chest_thump" } },
        { "t_s": 18.0, "motion": { "move": "spell_push_one_hand", "variant": 7 } },
        { "t_s": 23.0, "motion": { "move": "dance_arm_wave_sway" } },
    ]));
    let output = render(&played, None).unwrap();
    let track = output["machine_track"].as_array().unwrap();
    let asked: Vec<&Value> = track
        .iter()
        .filter(|step| !step["asked"].is_null())
        .collect();
    let keys: Vec<&Value> = asked.iter().map(|step| &step["asked"]).collect();
    assert_eq!(
        keys,
        [
            "dance_stomping_jig",
            "taunt_chest_thump",
            "spell_push_one_hand",
            "dance_arm_wave_sway"
        ]
    );
    for step in &asked {
        assert_eq!(step["outcome"], "started", "{step:?}");
        // A take past the last wraps round: the track says which was played.
        let (variant, takes) = (step["variant"].as_u64(), step["takes"].as_u64());
        let (variant, takes) = (variant.unwrap(), takes.unwrap());
        let wanted = if step["asked"] == "spell_push_one_hand" {
            7
        } else {
            0
        };
        assert_eq!(variant, wanted % takes, "{step:?}");
    }
    assert_eq!(asked[0]["fit"], "loop");
    assert_eq!(asked[1]["fit"], "whole_body");
    // The dance is still going round eight seconds on, and over a second after it
    // is let go; the figure stands free before the taunt and at the end.
    let action_at = |time_s: f64| {
        track
            .iter()
            .rfind(|step| step["t_s"].as_f64().unwrap() <= time_s && step["asked"].is_null())
            .map(|step| step["action"].clone())
            .unwrap()
    };
    assert_eq!(action_at(8.9), "dance_stomping_jig");
    assert_eq!(action_at(10.9), Value::Null);
    assert_eq!(action_at(29.9), Value::Null);
    assert_max_bone_turn_deg(&frames_as_clip(&output), 40.0, "emotes");

    // A move with no looping form cannot be asked to loop; a gait is no action; a
    // key that names nothing is refused.
    let looped = request(json!([
        { "t_s": 0.5, "motion": { "move": "taunt_chest_thump", "loop": true } },
    ]));
    assert!(render(&looped, None).is_err());
    let gait = request(json!([{ "t_s": 0.5, "motion": { "move": "walk" } }]));
    assert!(render(&gait, None).is_err());
    let unknown = json!({
        "label": "emotes",
        "duration_s": 2.0,
        "fps": 30.0,
        "machine": {
            "database": { "index": MOTIONS_INDEX },
            "script": [{ "t_s": 0.5, "motion": { "move": "dance_pirouette" } }],
        },
    });
    let refused = parse_request(&unknown.to_string())
        .ok()
        .map(|request| render(&request, None));
    assert!(!matches!(refused, Some(Ok(_))));
}

/// A duel request's spec.
fn duel(duel: Value) -> DuelSpec {
    match parse_stdin(&json!({ "duel": duel }).to_string()).expect("a duel request") {
        StdinRequest::Duel(duel) => *duel,
        StdinRequest::Preview(_) => panic!("a duel key makes a duel request"),
    }
}

#[test]
fn a_duel_times_every_dodge_to_its_attack_and_renders_both_figures_alike() {
    let figure = |weapon_class: &str, left_handed: bool| {
        json!({
            "height_m": 1.75,
            "hip_height_m": 0.93,
            "weapon_class": weapon_class,
            "left_handed": left_handed,
        })
    };
    let figures = json!([
        figure("two_handed_blade", false),
        figure("one_handed_blade", true)
    ]);
    // With no exchanges given, each figure attacks with every attack of its class,
    // turn about, and every attack is dodged.
    let rig = maren();
    let spec = duel(json!({ "database": { "index": MOTIONS_INDEX }, "figures": figures }));
    let output = render_duel(&spec, [Some(&rig), Some(&rig)]).unwrap();
    assert_eq!(output["ok"], true);
    // The distance is one the blows threaten from and the bodies keep clear at.
    let distance_m = output["distance_m"].as_f64().unwrap();
    assert!(
        (1.0..3.0).contains(&distance_m),
        "the distance: {distance_m}"
    );
    let tracks = output["figures"].as_array().unwrap();
    assert_eq!(tracks.len(), 2);

    // Each figure's track is an ordinary machine request's output, and both are as
    // long at the same rate.
    let fields = [
        "label",
        "summary",
        "backend",
        "terrain",
        "world_grounded",
        "feet_planted",
        "hold",
        "fps",
        "duration_s",
        "reflex_track",
        "footsteps",
        "machine_track",
        "combat_moves",
        "frames",
    ];
    for track in tracks {
        let object = track.as_object().unwrap();
        assert_eq!(object.len(), fields.len());
        assert!(fields.iter().all(|field| object.contains_key(*field)));
        assert_eq!(track["world_grounded"], true);
    }
    let frames = |track: &Value| track["frames"].as_array().unwrap().len();
    assert_eq!(frames(&tracks[0]), frames(&tracks[1]));
    assert_eq!(tracks[0]["fps"], tracks[1]["fps"]);
    assert_eq!(tracks[0]["duration_s"], tracks[1]["duration_s"]);
    let fps = tracks[0]["fps"].as_f64().unwrap();
    let clips = [frames_as_clip(&tracks[0]), frames_as_clip(&tracks[1])];
    let hip_height_m = 0.93;
    // The way a pose's hips face about the vertical, in degrees from the figure's own
    // +Z: the line from its mark to its opponent's.
    let facing_deg = |pose: &StandardPose| {
        let side = pose
            .rotation(StandardBone::Hips)
            .rotate(Vec3::new(1.0, 0.0, 0.0));
        (-side.z).atan2(side.x).to_degrees()
    };

    // Each track ends on the pose and place it starts from: it loops.
    for clip in &clips {
        assert_eq!(clip.poses().first(), clip.poses().last());
    }

    // No bone turns over 40 degrees in a frame.
    for (figure, clip) in clips.iter().enumerate() {
        assert_max_bone_turn_deg(clip, 40.0, &format!("figure {figure}"));
    }

    // Every exchange is an attack's release and the other figure's dodge peak, at most
    // two frames apart: by the schedule, and in the tracks themselves.
    let events = output["events"].as_array().unwrap();
    assert!(
        events.len() >= 16 && events.len().is_multiple_of(2),
        "{}",
        events.len()
    );
    let time_s = |event: &Value| event["t_s"].as_f64().unwrap();
    let frame_of = |time_s: f64| (time_s * fps).round() as usize;
    let mut attackers = [0, 0];
    for pair in events.chunks(2) {
        let (release, peak) = (&pair[0], &pair[1]);
        assert_eq!(release["kind"], "attack_release");
        assert_eq!(peak["kind"], "dodge_peak");
        let attacker = release["figure"].as_u64().unwrap() as usize;
        let defender = peak["figure"].as_u64().unwrap() as usize;
        assert_eq!(attacker + defender, 1);
        attackers[attacker] += 1;
        let apart = (time_s(release) - time_s(peak)).abs() * fps;
        assert!(
            apart <= 2.0,
            "{release} and {peak} are {apart} frames apart"
        );

        // The blow is delivered at the opponent: the attacker's hips face within 30
        // degrees of the line to it.
        let faced = facing_deg(&clips[attacker].poses()[frame_of(time_s(release))]);
        assert!(
            faced.abs() <= 30.0,
            "{release}: the attacker faces {faced} degrees off"
        );

        // The attacker's track releases the move then.
        let steps = |figure: usize| tracks[figure]["machine_track"].as_array().unwrap();
        let released = steps(attacker)
            .iter()
            .filter(|step| step["action"] == release["move"] && step["released"] == true)
            .map(|step| frame_of(time_s(step)))
            .min_by_key(|frame| frame.abs_diff(frame_of(time_s(release))))
            .expect("the attack releases");
        assert!(released.abs_diff(frame_of(time_s(release))) <= 1);

        // The defender has first evaded within a tenth of the most it does, by the
        // dodge's own measure from where it stood as the dodge was asked for, within
        // two frames of it.
        let asked = steps(defender)
            .iter()
            .filter(|step| step["asked"] == peak["move"])
            .map(|step| {
                assert_eq!(step["outcome"], "started");
                frame_of(time_s(step))
            })
            .rfind(|frame| *frame <= frame_of(time_s(peak)))
            .expect("the dodge is asked for");
        let ended = steps(defender)
            .iter()
            .filter(|step| step.get("travel").is_some() && step["action"].is_null())
            .map(|step| frame_of(time_s(step)))
            .find(|frame| *frame > asked)
            .expect("the dodge ends");
        let poses = &clips[defender].poses()[asked..ended];
        let evasion = MotionMove::from_key(peak["move"].as_str().unwrap())
            .and_then(MotionMove::evasion)
            .expect("a dodge evades");
        let body = BodyProportions::standard(0.93);
        let moved: Vec<f32> = poses
            .iter()
            .map(|pose| evasion.measure(&body, &poses[0], pose))
            .collect();
        let most = moved.iter().copied().fold(0.0, f32::max);
        let dodged = asked + moved.iter().position(|moved| *moved >= 0.9 * most).unwrap();
        assert!(
            dodged.abs_diff(released) <= 2,
            "{peak}: the dodge peaks at frame {dodged}, the blow lands at {released}"
        );
    }
    assert!(attackers[0] >= 4 && attackers[1] >= 4, "{attackers:?}");

    // Whenever a figure is back on guard (half a beat after its move ends, the blend
    // onto its own guard done) it faces within 15 degrees of the way it started.
    for (figure, clip) in clips.iter().enumerate() {
        let started = facing_deg(&clip.poses()[0]);
        let steps = tracks[figure]["machine_track"].as_array().unwrap();
        let on_guard = steps
            .iter()
            .filter(|step| step.get("travel").is_some() && step["action"].is_null());
        for step in on_guard {
            let frame = frame_of(time_s(step) + 0.4).min(clip.poses().len() - 1);
            let faced = facing_deg(&clip.poses()[frame]) - started;
            assert!(
                faced.abs() <= 15.0,
                "figure {figure} is back on guard {faced} degrees off at frame {frame}"
            );
        }
    }

    // Exchanges given are played as given: the distance is echoed, a parry answers
    // where asked, a defence is the one named, and a figure with no rig is posed in
    // place.
    let given = duel(json!({
        "database": { "index": MOTIONS_INDEX },
        "figures": figures,
        "distance_m": 1.25,
        "exchanges": [
            { "attacker": 1, "move": "thrust", "answer": "parry" },
            { "attacker": 0, "move": "strike_down", "answer": "dodge",
              "defence": "backstep" },
        ],
    }));
    let output = render_duel(&given, [None, None]).unwrap();
    assert_eq!(output["distance_m"], 1.25);
    let events = output["events"].as_array().unwrap();
    let named: Vec<(&Value, &Value)> = events
        .iter()
        .map(|event| (&event["kind"], &event["figure"]))
        .collect();
    assert_eq!(named[0], (&json!("attack_release"), &json!(1)));
    assert_eq!(named[1], (&json!("parry_peak"), &json!(0)));
    assert_eq!(named[2], (&json!("attack_release"), &json!(0)));
    assert_eq!(named[3], (&json!("dodge_peak"), &json!(1)));
    assert_eq!(events[3]["move"], "backstep");
    // A figure with no rig is posed in the world all the same, by its hip height: it
    // goes where its moves carry it, and no joint of it sinks under the floor.
    let body = BodyProportions::standard(hip_height_m);
    for track in output["figures"].as_array().unwrap() {
        assert_eq!(track["world_grounded"], true);
        assert_eq!(track["feet_planted"], false);
        let clip = frames_as_clip(track);
        let lowest_m = clip
            .poses()
            .iter()
            .flat_map(|pose| body.joint_positions(pose))
            .map(|joint| joint.y)
            .fold(f32::INFINITY, f32::min);
        assert!(lowest_m >= -1e-3, "a joint is {lowest_m} m under the floor");
        let furthest = clip
            .poses()
            .iter()
            .map(|pose| pose.hips_travel().length())
            .fold(0.0, f32::max);
        assert!(furthest > 0.3, "the figures move: {furthest} hip heights");
    }

    // What cannot be played is refused by name.
    let refused = |change: &dyn Fn(&mut Value)| {
        let mut request = json!({
            "database": { "index": MOTIONS_INDEX },
            "figures": figures,
            "exchanges": [{ "attacker": 0, "move": "thrust", "answer": "dodge" }],
        });
        change(&mut request);
        render_duel(&duel(request), [None, None]).expect_err("the duel is refused")
    };
    let unknown = refused(&|duel| duel["figures"][1]["weapon_class"] = json!("spoon"));
    assert!(unknown.contains("unknown weapon class spoon"), "{unknown}");
    let third = refused(&|duel| duel["exchanges"][0]["attacker"] = json!(2));
    assert!(third.contains("attacker is 0 or 1"), "{third}");
    let dance = refused(&|duel| duel["exchanges"][0]["move"] = json!("pirouette"));
    assert!(dance.contains("unknown move pirouette"), "{dance}");
    let guard = refused(&|duel| duel["exchanges"][0]["move"] = json!("guard"));
    assert!(guard.contains("guard is not an attack"), "{guard}");
    let classed = refused(&|duel| duel["database"]["weapon_class"] = json!("bow"));
    assert!(classed.contains("each figure names its own"), "{classed}");
    // A request with a `duel` key is a duel, and takes nothing beside it.
    let beside = json!({ "duel": { "database": { "index": MOTIONS_INDEX } }, "label": "x" });
    assert!(parse_stdin(&beside.to_string()).is_err());
    let ordinary = serde_json::to_string(&scenario("walk_ramp").unwrap()).unwrap();
    assert!(matches!(
        parse_stdin(&ordinary),
        Ok(StdinRequest::Preview(_))
    ));
}

/// Two bodies fight without passing through each other and their blows still
/// threaten, for four pairs (a 1.1 m figure against a 1.95 m one among them): on
/// every frame no joint of one figure is within 0.35 m of any joint of the other (an
/// attacker's hands on its weapon aside), a defender's hips never come nearer the
/// attacker's mark than 0.8 of the distance, and at each release the weapon's line
/// (from the weapon hand a weapon's length ahead) passes within 0.3 m, seen from
/// above, of where the defender's chest was as the attack began. A figure whose
/// reach is the shorter (`out_ranged`: figure 0 of the last pair) walks in before
/// its blow and is back on its mark to defend; no bone of either turns over 40
/// degrees in a frame.
fn assert_duels(pairs: &[[(f32, f32, &str, bool); 2]], out_ranged: bool) {
    let rig = maren();
    // The figure whose blows would fall short from its mark.
    let out_ranged = out_ranged.then_some((pairs.len() - 1, 0));
    for (pair_index, pair) in pairs.iter().copied().enumerate() {
        let figures: Vec<Value> = pair
            .iter()
            .map(|(height_m, hip_height_m, weapon_class, left_handed)| {
                json!({
                    "height_m": height_m,
                    "hip_height_m": hip_height_m,
                    "weapon_class": weapon_class,
                    "left_handed": left_handed,
                })
            })
            .collect();
        let spec = duel(json!({ "database": { "index": MOTIONS_INDEX }, "figures": figures }));
        let output = render_duel(&spec, [Some(&rig), Some(&rig)]).unwrap();
        let named = format!("{} against {}", pair[0].2, pair[1].2);
        let distance_m = output["distance_m"].as_f64().unwrap() as f32;
        let fps = output["figures"][0]["fps"].as_f64().unwrap();
        let frame_of = |event: &Value| (event["t_s"].as_f64().unwrap() * fps).round() as usize;
        let events = output["events"].as_array().unwrap();
        let releases: Vec<&Value> = events
            .iter()
            .filter(|event| event["kind"] == "attack_release")
            .collect();
        assert!(releases.len() >= 8, "{named}: {} exchanges", releases.len());

        // Each figure's joints in its own frame, the frames it attacks through, and
        // the hands on its weapon.
        let bodies = pair.map(|(_, hip_height_m, ..)| BodyProportions::standard(hip_height_m));
        let joints: Vec<Vec<[Vec3; StandardBone::ALL.len()]>> = (0..2)
            .map(|figure| {
                frames_as_clip(&output["figures"][figure])
                    .poses()
                    .iter()
                    .map(|pose| bodies[figure].joint_positions(pose))
                    .collect()
            })
            .collect();
        let frames = joints[0].len();
        let steps = |figure: usize| {
            output["figures"][figure]["machine_track"]
                .as_array()
                .unwrap()
        };
        for figure in 0..2 {
            assert_max_bone_turn_deg(
                &frames_as_clip(&output["figures"][figure]),
                40.0,
                &format!("{named}: figure {figure}"),
            );
            // Where its hips are from where they stood on its mark, seen from above,
            // as it is asked for each move: ahead of the mark for a blow stepped
            // into, on it to defend.
            let walked = steps(figure).iter().any(|step| step["travel"] == "walk");
            assert_eq!(walked, Some((pair_index, figure)) == out_ranged, "{named}");
            let stood = joints[figure][0][StandardBone::Hips.index()];
            for step in steps(figure).iter().filter(|step| !step["asked"].is_null()) {
                let at = joints[figure][frame_of(step)][StandardBone::Hips.index()];
                let attacks = releases
                    .iter()
                    .any(|release| release["figure"] == figure && release["move"] == step["asked"]);
                let (ahead_m, off_m) = (at.z - stood.z, (at.x - stood.x).hypot(at.z - stood.z));
                if walked && attacks {
                    assert!(ahead_m > 0.1, "{named}: {step} from {ahead_m} m ahead");
                } else {
                    assert!(off_m < 0.08, "{named}: {step} from {off_m} m off its mark");
                }
            }
        }
        let attacks: Vec<Vec<bool>> = (0..2)
            .map(|figure| {
                let mut attacking = vec![false; frames];
                let mut now = false;
                let mut next = 0;
                for (frame, attacks) in attacking.iter_mut().enumerate() {
                    while let Some(step) = steps(figure)
                        .get(next)
                        .filter(|step| frame_of(step) <= frame)
                    {
                        next += 1;
                        if step.get("travel").is_some() {
                            now = releases.iter().any(|release| {
                                release["figure"] == figure && release["move"] == step["action"]
                            });
                        }
                    }
                    *attacks = now;
                }
                attacking
            })
            .collect();
        let weapons = pair.map(|(.., key, _)| WeaponClass::from_key(key).unwrap());
        let main_hand = |figure: usize| {
            if pair[figure].3 {
                StandardBone::LeftHand
            } else {
                StandardBone::RightHand
            }
        };
        let on_weapon = |figure: usize, bone: StandardBone| {
            let two_handed = weapons[figure].default_secondary_grip_m().is_some();
            bone == main_hand(figure)
                || two_handed && matches!(bone, StandardBone::LeftHand | StandardBone::RightHand)
        };
        // The second figure stands `distance_m` from the first, facing it.
        let faced = |point: Vec3| Vec3::new(-point.x, point.y, distance_m - point.z);
        let hips = StandardBone::Hips.index();

        for frame in 0..frames {
            for ours in StandardBone::ALL {
                if attacks[0][frame] && on_weapon(0, ours) {
                    continue;
                }
                for theirs in StandardBone::ALL {
                    if attacks[1][frame] && on_weapon(1, theirs) {
                        continue;
                    }
                    let apart_m = (faced(joints[1][frame][theirs.index()])
                        - joints[0][frame][ours.index()])
                    .length();
                    assert!(
                        apart_m >= 0.35,
                        "{named}: {ours:?} and {theirs:?} are {apart_m} m apart at frame {frame}"
                    );
                }
            }
            for defender in 0..2 {
                if attacks[1 - defender][frame] {
                    let at = joints[defender][frame][hips];
                    let from_mark_m = at.x.hypot(distance_m - at.z);
                    assert!(
                        from_mark_m >= 0.8 * distance_m - 0.01,
                        "{named}: the defender closes to {from_mark_m} m at frame {frame}"
                    );
                }
            }
        }

        for release in releases {
            let attacker = release["figure"].as_u64().unwrap() as usize;
            let began = steps(attacker)
                .iter()
                .filter(|step| step["asked"] == release["move"])
                .map(frame_of)
                .filter(|frame| *frame <= frame_of(release))
                .max()
                .expect("the attack was asked for");
            let chest = joints[1 - attacker][began][StandardBone::UpperChest.index()];
            let hand = joints[attacker][frame_of(release)][main_hand(attacker).index()];
            // From above, in the attacker's frame: the chest against the line from
            // the hand to a weapon's length ahead of it.
            let (across_m, ahead_m) = (-chest.x - hand.x, distance_m - chest.z - hand.z);
            let past_m = (ahead_m - ahead_m.clamp(0.0, weapons[attacker].default_length_m())).abs();
            let miss_m = across_m.hypot(past_m);
            assert!(
                miss_m <= 0.3,
                "{named}: {release} passes {miss_m} m from the chest"
            );
        }
    }
}

// Each figure's height, hip height, weapon class and whether it is left-handed.
const DUEL_EVEN: [(f32, f32, &str, bool); 2] = [
    (1.75, 0.93, "two_handed_blade", false),
    (1.95, 1.03, "staff", false),
];
const DUEL_LEFT_HANDED: [(f32, f32, &str, bool); 2] = [
    (1.75, 0.93, "one_handed_blade", true),
    (1.4, 0.74, "two_handed_hafted", false),
];
const DUEL_SMALL: [(f32, f32, &str, bool); 2] = [
    (1.1, 0.58, "polearm", false),
    (1.95, 1.03, "one_handed_blade", false),
];
const DUEL_OUT_RANGED: [(f32, f32, &str, bool); 2] = [
    (1.1, 0.58, "one_handed_blade", false),
    (1.95, 1.03, "two_handed_hafted", false),
];

#[test]
fn duelling_bodies_keep_clear_of_each_other_and_every_blow_threatens() {
    assert_duels(&[DUEL_EVEN, DUEL_LEFT_HANDED], false);
}

#[test]
fn a_small_figure_duels_a_tall_one() {
    assert_duels(&[DUEL_SMALL], false);
}

#[test]
fn an_out_ranged_figure_walks_in_for_its_blows_and_back_to_defend() {
    assert_duels(&[DUEL_OUT_RANGED], true);
}

#[test]
fn a_combat_machine_plays_moves_falls_to_the_ragdoll_and_gets_up() {
    let request = combat_request(
        json!({ "weapon": "two_handed_blade" }),
        json!([
            { "t_s": 0.5, "combat_move": "slash" },
            { "t_s": 0.9, "ragdoll": { "impulse_ns": [0.0, 5.0, -90.0] } },
            { "t_s": 6.0, "recover": true },
        ]),
    );
    let output = render(&request, None).unwrap();
    let track = output["machine_track"].as_array().unwrap();
    let has = |wanted: Value| {
        track.iter().any(|step| {
            wanted
                .as_object()
                .unwrap()
                .iter()
                .all(|(key, value)| step.get(key) == Some(value))
        })
    };
    assert!(has(
        json!({ "asked": "slash", "outcome": "started", "group": "attack" })
    ));
    assert!(has(json!({ "ragdoll": "takes_over" })));
    assert!(has(json!({ "ragdoll": "recovers", "settled": true })));
    let get_up = track
        .iter()
        .find_map(|step| step.get("get_up"))
        .and_then(Value::as_str)
        .unwrap();
    assert!(has(json!({ "action": get_up, "off_feet": true })));
    // The body lies low, then stands again where it fell.
    let clip = frames_as_clip(&output);
    let hips_y = |time_s: f32| clip.sample(time_s, false).hips_travel().y;
    assert!(hips_y(5.5) < -0.6, "lying at {}", hips_y(5.5));
    assert!(hips_y(11.9).abs() < 0.12, "standing at {}", hips_y(11.9));
    // No frame jumps: not at the hand-over, and not at the recovery.
    let frames = output["frames"].as_array().unwrap();
    let hips = |frame: &Value| {
        let at = frame["hips_travel"].as_array().unwrap();
        Vec3::new(
            at[0].as_f64().unwrap() as f32,
            at[1].as_f64().unwrap() as f32,
            at[2].as_f64().unwrap() as f32,
        )
    };
    for pair in frames.windows(2) {
        let step = (hips(&pair[1]) - hips(&pair[0])).length();
        assert!(step < 0.25, "the hips jump {step} hip heights in a frame");
    }

    let unknown = combat_request(json!({}), json!([{ "t_s": 0.5, "combat_move": "nope" }]));
    assert!(
        render(&unknown, None).is_err(),
        "an unknown move is refused"
    );
    let mut bare = combat_request(json!({}), json!([{ "t_s": 0.5, "recover": true }]));
    bare.machine.as_mut().unwrap().combat = None;
    assert!(render(&bare, None).is_err(), "a recovery needs the catalog");
}

#[test]
fn a_showcase_plays_every_move_of_its_group_in_turn() {
    let request = combat_request(json!({ "showcase": "defense" }), json!([]));
    let output = render(&request, None).unwrap();
    let track = output["machine_track"].as_array().unwrap();
    for combat_move in CombatMove::ALL {
        let asked = track
            .iter()
            .any(|step| step["asked"] == combat_move.id().as_str() && step["outcome"] == "started");
        assert_eq!(
            asked,
            combat_move.group() == CombatGroup::Defense,
            "{combat_move:?}"
        );
    }
    assert!(
        output["duration_s"].as_f64().unwrap() > 12.0,
        "it lasts as long as its moves"
    );
    assert_eq!(
        output["combat_moves"].as_array().unwrap().len(),
        CombatMove::ALL.len()
    );

    // A listed move that starts lying is brought there first, and the body is stood
    // up again after.
    let one = combat_request(json!({ "moves": ["prone_crawl"] }), json!([]));
    let output = render(&one, None).unwrap();
    let asked: Vec<&str> = output["machine_track"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|step| step["asked"].as_str())
        .collect();
    assert_eq!(
        asked,
        ["death_collapse", "prone_crawl", "get_up_from_front"]
    );
    let unknown = combat_request(json!({ "moves": ["nope"] }), json!([]));
    assert!(render(&unknown, None).is_err());
}

#[test]
fn malformed_requests_and_flags_are_refused() {
    assert_eq!(
        parse_request("{\n  \"label\": 3"),
        Err(AnimError::InvalidPreviewRequest {
            line: 2,
            column: 12
        })
    );
    assert!(parse_request(r#"{"label": "x", "duration_s": 1, "layers": [], "extra": 1}"#).is_err());
    assert!(run_cli(vec!["--scenario".into(), "nope".into()]).is_err());
    assert!(run_cli(vec!["--height".into(), "tall".into()]).is_err());
    let empty = PreviewRequest {
        layers: Vec::new(),
        ..scenario("synth_spell_walk").unwrap()
    };
    assert!(render(&empty, None).is_err());
    let walk = scenario("walk_ramp").unwrap();
    assert!(render(&walk, None).is_err(), "foot placement needs a rig");
}
