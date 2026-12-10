use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::net::TcpListener;

use df_battle_script::{BattleConfig, BattleRuntime, BattleSnapshot, FlatGrid};
use df_battlefield::timeline::{ReplayList, SeekTarget, TimelineMode, TimelineView};

use crate::catalog::LevelCatalog;
use crate::catalog_tests::catalog_directory;
use crate::hand::seats::OpenSeats;
use crate::narration::{Moment, NarratedLine};
use crate::replay::{ReplayError, ReplayLine, ReplaySource, Timeline, list_replays, read_replay};
use crate::routes::{BattleHost, BattleSettings};
use crate::routes_tests::request;
use crate::serve::dev_server_router;

/// A duel whose whole state is in the ECS: each tick is one combatant's turn, an attack with a d20
/// and, on a hit, a d6, chosen by `tactics.choose`.
const ENCOUNTER: &str = r#"return {
    { id = "hero", name = "Hero", side = "heroes", col = 0, row = 0 },
    { id = "goblin", name = "Goblin", side = "enemies", col = 1, row = 0 },
}"#;
const TURNS: &str = r#"local turns = {}
function turns.start(encounter)
    local order, index = {}, {}
    for _, spec in ipairs(encounter) do
        local entity = ecs.spawn()
        ecs.set(entity, "Combatant", { id = spec.id, name = spec.name, side = spec.side,
            kind = spec.id, size = "medium" })
        ecs.set(entity, "Position", { col = spec.col, row = spec.row })
        ecs.set(entity, "Health", { hp = 40, max = 40, temp = 0 })
        index[spec.id] = entity
        order[#order + 1] = spec.id
    end
    ecs.set_resource("battle.index", index)
    ecs.set_resource("battle.turn", { round = 1, order = order, index = 1, active = order[1] })
    ecs.set_resource("battle.state", { phase = "running" })
end
function turns.tick()
    local turn = ecs.get_resource("battle.turn")
    local index = ecs.get_resource("battle.index")
    local id = turn.active
    local foe = id == "hero" and "goblin" or "hero"
    local action = require("tactics").choose(id, foe)
    if action.kind == "attack" then
        local roll = host.roll(1, 20)[1]
        host.event("attack_roll", { attacker = id, target = foe, roll = roll })
        if roll >= 8 then
            local damage = host.roll(1, 6)[1]
            local health = ecs.get(index[foe], "Health")
            health.hp = health.hp - damage
            ecs.set(index[foe], "Health", health)
            host.event("damage", { target = foe, amount = damage })
            if health.hp <= 0 then
                ecs.set_resource("battle.state", { phase = "ended", winner = id })
            end
        end
    end
    turn.index = turn.index % #turn.order + 1
    if turn.index == 1 then turn.round = turn.round + 1 end
    turn.active = turn.order[turn.index]
    ecs.set_resource("battle.turn", turn)
end
return turns"#;
const TACTICS: &str =
    r#"return { choose = function(id, foe) return { kind = "attack", target = foe } end }"#;
/// The same tactics with a changed answer: re-simulating with it diverges at the first decision.
const CHANGED_TACTICS: &str = r#"return { choose = function(id, foe)
    return { kind = "attack", target = foe, changed = true }
end }"#;

fn write(directory: &Path, file: &str, text: &str) {
    let path = directory.join(file);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("folder");
    std::fs::write(path, text).expect("written");
}

/// The duel's scripts in a temporary assets folder.
fn duel_assets() -> tempfile::TempDir {
    let assets = tempfile::tempdir().expect("temporary folder");
    write(assets.path(), "scripts/encounter.lua", ENCOUNTER);
    write(assets.path(), "scripts/turns.lua", TURNS);
    write(assets.path(), "scripts/tactics.lua", TACTICS);
    assets
}

fn real_assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle")
}

fn source(replays: &Path) -> ReplaySource {
    ReplaySource {
        level: "aaaaaaaa".to_owned(),
        scene: "test".to_owned(),
        seed: 7,
        preset: None,
        party: Vec::new(),
        directory: replays.to_owned(),
    }
}

fn runtime(assets: impl AsRef<Path>, source: &ReplaySource) -> BattleRuntime {
    BattleRuntime::new(BattleConfig {
        assets_root: assets.as_ref().to_owned(),
        seed: source.seed,
        grid: Arc::new(FlatGrid::new(20, 14)),
        level_id: source.level.clone(),
        scene_id: source.scene.clone(),
        preset: source.preset.clone(),
        party: source.party.clone(),
    })
    .expect("the battle starts")
}

/// `ticks` paced ticks of live play.
fn play(timeline: &mut Timeline, runtime: &BattleRuntime, ticks: usize) {
    for _ in 0..ticks {
        let advance = timeline.advance(runtime).expect("a tick");
        assert_eq!((advance.error, advance.diverged), (None, false));
    }
}

/// Every combatant's components: what a view of the battle shows.
fn components(snapshot: &BattleSnapshot) -> Vec<String> {
    snapshot
        .combatants
        .iter()
        .map(|combatant| serde_json::to_string(&combatant.components).expect("json"))
        .collect()
}

fn view(timeline: &Timeline) -> TimelineView {
    timeline.view(false, 0)
}

#[test]
fn seeking_back_and_forward_re_simulates_the_recorded_fight_on_the_real_scripts() {
    let replays = tempfile::tempdir().expect("temporary folder");
    let (assets, source) = (real_assets(), source(replays.path()));
    let runtime = runtime(&assets, &source);
    let mut timeline = Timeline::begin(&runtime, source).expect("recording");
    play(&mut timeline, &runtime, 30);
    let end = timeline.position();
    assert!(end > 10, "the fight lasted {end} steps");
    let at_end = runtime.snapshot().expect("a snapshot");
    let starts: Vec<u32> = view(&timeline)
        .steps
        .iter()
        .filter(|step| step.turn_start)
        .map(|step| step.step)
        .collect();
    assert!(starts.len() > 2);
    assert!(timeline.recording().checkpoints.len() == starts.len() + 1);

    // Between two checkpoints, then back to the start, then forward to the end.
    let middle = (1..end)
        .find(|step| !starts.contains(step) && *step > starts[0])
        .expect("a step inside a turn");
    assert_eq!(
        timeline.seek(&runtime, SeekTarget::Step(middle)).ok(),
        Some(middle)
    );
    assert_eq!(view(&timeline).mode, TimelineMode::Review);
    assert_eq!(timeline.seek(&runtime, SeekTarget::Step(0)).ok(), Some(0));
    assert_eq!(timeline.seek(&runtime, SeekTarget::Steps(3)).ok(), Some(3));
    assert_eq!(timeline.seek(&runtime, SeekTarget::End).ok(), Some(end));
    assert_eq!(view(&timeline).mode, TimelineMode::Live);
    assert_eq!(
        components(&runtime.snapshot().expect("a snapshot")),
        components(&at_end)
    );
    assert_eq!(runtime.snapshot().expect("a snapshot").feed, at_end.feed);

    // Turn steps land on turn starts (back from the end: the last start before it, the end itself
    // being a turn start when the fight stopped on one); an event seeks to the step that added it.
    assert_eq!(
        timeline.seek(&runtime, SeekTarget::Turns(-1)).ok(),
        Some(
            starts
                .iter()
                .rev()
                .find(|start| **start < end)
                .copied()
                .unwrap_or(0)
        )
    );
    timeline.seek(&runtime, SeekTarget::Step(0)).expect("seeks");
    assert_eq!(
        timeline.seek(&runtime, SeekTarget::Turns(2)).ok(),
        Some(starts[1])
    );
    let event = timeline.recording().steps[4]
        .trace
        .events
        .first()
        .map(|event| event.seq);
    if let Some(seq) = event {
        assert_eq!(
            timeline.seek(&runtime, SeekTarget::Event(seq)).ok(),
            Some(5)
        );
    }
}

#[test]
fn playing_while_reviewing_re_simulates_one_step_a_tick_and_then_plays_on_live() {
    let (assets, replays) = (
        duel_assets(),
        tempfile::tempdir().expect("temporary folder"),
    );
    let source = source(replays.path());
    let runtime = runtime(&assets, &source);
    let mut timeline = Timeline::begin(&runtime, source).expect("recording");
    play(&mut timeline, &runtime, 6);
    timeline.seek(&runtime, SeekTarget::Step(4)).expect("seeks");
    play(&mut timeline, &runtime, 2);
    assert_eq!((timeline.position(), timeline.recording().end()), (6, 6));
    play(&mut timeline, &runtime, 1);
    assert_eq!((timeline.position(), timeline.recording().end()), (7, 7));
    let saved = read_replay(replays.path(), timeline.id()).expect("the file reads back");
    assert_eq!(&saved, timeline.recording());
}

#[test]
fn a_changed_script_is_reported_at_the_first_step_that_differs() {
    let (assets, replays) = (
        duel_assets(),
        tempfile::tempdir().expect("temporary folder"),
    );
    let source = source(replays.path());
    let runtime = runtime(&assets, &source);
    let mut timeline = Timeline::begin(&runtime, source).expect("recording");
    play(&mut timeline, &runtime, 6);
    timeline.seek(&runtime, SeekTarget::Step(2)).expect("seeks");
    // The runtime reloads saved files (here a longer one) before its next call.
    write(assets.path(), "scripts/tactics.lua", CHANGED_TACTICS);
    assert_eq!(timeline.seek(&runtime, SeekTarget::End).ok(), Some(3));
    let shown = view(&timeline);
    assert_eq!(shown.mode, TimelineMode::Diverged);
    let divergence = shown.divergence.expect("a divergence");
    assert_eq!(
        (divergence.step, divergence.what.as_str()),
        (3, "decision 1")
    );
    assert!(divergence.found.contains("changed") && !divergence.expected.contains("changed"));
    // Paced ticks wait where it diverged; seeking elsewhere clears it.
    let advance = timeline.advance(&runtime).expect("a tick");
    assert_eq!((advance.diverged, timeline.position()), (false, 3));
    timeline.seek(&runtime, SeekTarget::Step(1)).expect("seeks");
    assert_eq!(view(&timeline).divergence, None);
}

#[test]
fn a_recording_that_differs_from_what_the_scripts_do_is_reported_when_loaded() {
    let (assets, replays) = (
        duel_assets(),
        tempfile::tempdir().expect("temporary folder"),
    );
    let source = source(replays.path());
    let recorder = runtime(&assets, &source);
    let mut timeline = Timeline::begin(&recorder, source.clone()).expect("recording");
    play(&mut timeline, &recorder, 5);
    let id = timeline.id().to_owned();
    // Another die face in the file: the replay hands it out, and the events differ from it.
    let path = replays.path().join(format!("{id}.jsonl"));
    let text = std::fs::read_to_string(&path).expect("the file");
    let mut lines: Vec<ReplayLine> = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("a line"))
        .collect();
    let Some(ReplayLine::Step(step)) = lines
        .iter_mut()
        .find(|line| matches!(line, ReplayLine::Step(step) if step.step == 4))
    else {
        panic!("step 4 is recorded");
    };
    let face = &mut step.trace.rolls[0].faces[0];
    *face = if *face == 20 { 1 } else { *face + 1 };
    let tampered: String = lines
        .iter()
        .map(|line| serde_json::to_string(line).expect("json") + "\n")
        .collect();
    std::fs::write(&path, tampered).expect("written");

    let loaded = read_replay(replays.path(), &id).expect("the file reads back");
    let fresh = runtime(&assets, &source);
    let mut replay = Timeline::open(&fresh, loaded, source).expect("opens");
    assert_eq!(replay.seek(&fresh, SeekTarget::End).ok(), Some(4));
    let divergence = view(&replay).divergence.expect("a divergence");
    assert_eq!((divergence.step, divergence.what.as_str()), (4, "event 1"));
}

#[test]
fn a_loaded_replay_plays_back_in_a_new_runtime_and_live_play_past_its_end_branches() {
    let replays = tempfile::tempdir().expect("temporary folder");
    let (assets, source) = (real_assets(), source(replays.path()));
    let first = runtime(&assets, &source);
    let mut recorded = Timeline::begin(&first, source.clone()).expect("recording");
    play(&mut recorded, &first, 12);
    let end = recorded.position();
    assert_eq!(end, 12, "the fight is still on");
    let at_end = first.snapshot().expect("a snapshot");
    let id = recorded.id().to_owned();
    let file = replays.path().join(format!("{id}.jsonl"));
    let bytes = std::fs::read(&file).expect("the file");

    let loaded = read_replay(replays.path(), &id).expect("the file reads back");
    let second = runtime(&assets, &source);
    let mut replay = Timeline::open(&second, loaded, source).expect("opens");
    assert_eq!(
        (replay.position(), view(&replay).mode),
        (0, TimelineMode::Review)
    );
    assert_eq!(replay.seek(&second, SeekTarget::End).ok(), Some(end));
    assert_eq!(view(&replay).divergence, None);
    assert_eq!(
        components(&second.snapshot().expect("a snapshot")),
        components(&at_end)
    );
    play(&mut replay, &second, 1);
    let branch = view(&replay);
    assert_ne!(branch.replay, id);
    assert_eq!(branch.parent.as_deref(), Some(id.as_str()));
    assert_eq!((branch.position, branch.end), (end + 1, end + 1));
    assert_eq!(
        std::fs::read(&file).expect("the file"),
        bytes,
        "the old file is kept"
    );
    let listed = list_replays(replays.path(), Some("aaaaaaaa"));
    assert_eq!(listed.replays.len(), 2);
    assert_eq!(listed.replays[0].parent.as_deref(), Some(id.as_str()));
}

#[test]
fn resuming_from_a_rewound_point_branches_into_a_new_replay_and_keeps_the_old_file() {
    let (assets, replays) = (
        duel_assets(),
        tempfile::tempdir().expect("temporary folder"),
    );
    let source = source(replays.path());
    let runtime = runtime(&assets, &source);
    let mut timeline = Timeline::begin(&runtime, source).expect("recording");
    play(&mut timeline, &runtime, 8);
    let old = timeline.id().to_owned();
    let old_file = replays.path().join(format!("{old}.jsonl"));
    let old_bytes = std::fs::read(&old_file).expect("the file");
    timeline.seek(&runtime, SeekTarget::Step(3)).expect("seeks");
    timeline.resume(&runtime).expect("resumes");
    let shown = view(&timeline);
    assert_eq!(
        (shown.mode, shown.position, shown.end),
        (TimelineMode::Live, 3, 3)
    );
    assert_eq!(shown.parent.as_deref(), Some(old.as_str()));
    play(&mut timeline, &runtime, 2);
    let branch = read_replay(replays.path(), timeline.id()).expect("the branch reads back");
    assert_eq!(branch.end(), 5);
    assert_eq!(
        branch.header.parent.as_ref().map(|parent| parent.step),
        Some(3)
    );
    assert_eq!(std::fs::read(&old_file).expect("the file"), old_bytes);
    assert_eq!(read_replay(replays.path(), &old).expect("reads").end(), 8);
}

#[test]
fn resuming_from_a_divergence_keeps_the_new_outcome_as_the_branch_step() {
    let (assets, replays) = (
        duel_assets(),
        tempfile::tempdir().expect("temporary folder"),
    );
    let source = source(replays.path());
    let runtime = runtime(&assets, &source);
    let mut timeline = Timeline::begin(&runtime, source).expect("recording");
    play(&mut timeline, &runtime, 4);
    timeline.seek(&runtime, SeekTarget::Step(1)).expect("seeks");
    write(assets.path(), "scripts/tactics.lua", CHANGED_TACTICS);
    assert_eq!(timeline.seek(&runtime, SeekTarget::End).ok(), Some(2));
    timeline.resume(&runtime).expect("resumes");
    let shown = view(&timeline);
    assert_eq!(
        (shown.mode, shown.position, shown.end),
        (TimelineMode::Live, 2, 2)
    );
    let decision = &timeline.recording().steps[1].trace.decisions[0].action;
    assert_eq!(decision["changed"], serde_json::json!(true));
}

#[test]
fn replay_ids_that_could_leave_the_folder_are_refused() {
    let replays = tempfile::tempdir().expect("temporary folder");
    for id in ["../secret", "a/b", "", "a.b"] {
        assert!(matches!(
            read_replay(replays.path(), id),
            Err(ReplayError::InvalidId)
        ));
    }
    assert!(matches!(
        read_replay(replays.path(), "missing"),
        Err(ReplayError::Unknown(_))
    ));
}

/// The duel served on a free loopback port, its paced ticks an hour apart; the folders it uses.
async fn serve_duel() -> (std::net::SocketAddr, [tempfile::TempDir; 4]) {
    let (levels, package, assets) = (
        catalog_directory(),
        tempfile::tempdir().expect("temporary folder"),
        duel_assets(),
    );
    let replays = tempfile::tempdir().expect("temporary folder");
    let catalog = LevelCatalog::load(levels.path()).expect("a catalog");
    let settings = BattleSettings {
        assets_directory: assets.path().to_owned(),
        seed: 1,
        tick: std::time::Duration::from_secs(3600),
        preset: None,
        party: None,
        replays_directory: replays.path().to_owned(),
    };
    let host = BattleHost::new(
        catalog,
        settings,
        package.path().to_owned(),
        Vec::new(),
        Arc::new(OpenSeats),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("an address");
    tokio::spawn(async move { axum::serve(listener, dev_server_router(Arc::new(host))).await });
    (address, [levels, package, assets, replays])
}

/// The answer to `method path`, read as `T` when it is a success.
async fn answer<T: serde::de::DeserializeOwned>(
    address: std::net::SocketAddr,
    method: &str,
    path: &str,
) -> Result<T, u16> {
    let (status, _, body) = request(address, method, path).await;
    if status != 200 {
        return Err(status);
    }
    Ok(serde_json::from_slice(&body).expect("json"))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_timeline_routes_seek_resume_list_and_load_replays() {
    let (address, _folders) = serve_duel().await;
    let level = "aaaaaaaa";
    let shown: TimelineView = answer(address, "GET", &format!("/battle/timeline/{level}"))
        .await
        .expect("a timeline");
    assert_eq!(
        (shown.mode, shown.level.as_str()),
        (TimelineMode::Live, level)
    );
    for _ in 0..4 {
        let (status, _, _) =
            request(address, "POST", &format!("/dev/battle/step?level={level}")).await;
        assert_eq!(status, 200);
    }
    let live: TimelineView = answer(address, "GET", &format!("/battle/timeline/{level}"))
        .await
        .expect("a timeline");
    assert!(live.end >= 4 && live.position == live.end);
    assert!(
        live.steps
            .iter()
            .all(|step| step.turn_start && step.events > 0)
    );

    let back: TimelineView = answer(
        address,
        "POST",
        &format!("/dev/battle/timeline/seek?level={level}&steps=-2"),
    )
    .await
    .expect("seeks");
    assert_eq!(
        (back.mode, back.position),
        (TimelineMode::Review, live.end - 2)
    );
    let state: df_battlefield::wire::BattleView =
        answer(address, "GET", &format!("/battle/state/{level}"))
            .await
            .expect("a state");
    assert_eq!(
        state.feed.last().map(|line| line.seq),
        live.steps[back.position as usize - 1]
            .first_event
            .map(|first| first + u64::from(live.steps[back.position as usize - 1].events) - 1)
    );
    let both = request(
        address,
        "POST",
        &format!("/dev/battle/timeline/seek?level={level}&steps=1&end=true"),
    )
    .await;
    assert_eq!(both.0, 400);

    let branch: TimelineView = answer(
        address,
        "POST",
        &format!("/dev/battle/timeline/resume?level={level}"),
    )
    .await
    .expect("resumes");
    assert_eq!(
        (branch.mode, branch.end),
        (TimelineMode::Live, live.end - 2)
    );
    assert_eq!(branch.parent.as_deref(), Some(live.replay.as_str()));
    assert!(branch.playing);

    let listed: ReplayList = answer(address, "GET", &format!("/battle/replays?level={level}"))
        .await
        .expect("a list");
    assert_eq!(listed.replays.len(), 2);
    let loaded: TimelineView = answer(
        address,
        "POST",
        &format!("/dev/battle/replays/load?level={level}&id={}", live.replay),
    )
    .await
    .expect("loads");
    assert_eq!(
        (
            loaded.replay.as_str(),
            loaded.position,
            loaded.end,
            loaded.playing
        ),
        (live.replay.as_str(), 0, live.end, false)
    );
    let refused = |id: &'static str| async move {
        request(
            address,
            "POST",
            &format!("/dev/battle/replays/load?level={level}&id={id}"),
        )
        .await
        .0
    };
    assert_eq!(refused("..%2Fsecret").await, 400);
    assert_eq!(refused("missing").await, 404);
}

#[test]
fn the_dm_s_line_is_recorded_at_its_step_and_read_back_with_the_replay() {
    let replays = tempfile::tempdir().expect("temporary folder");
    let (assets, source) = (real_assets(), source(replays.path()));
    let first = runtime(&assets, &source);
    let mut recorded = Timeline::begin(&first, source.clone()).expect("recording");
    let line = |number| NarratedLine {
        number,
        moment: Moment::BigHit,
        seq: 7,
        text: "The goblin reels.".to_owned(),
        voice: "narrator".to_owned(),
        clip: "clip.mp3".to_owned(),
        duration_ms: 1800,
    };
    assert!(
        !recorded.record_narration(line(1)),
        "nothing narrates step 0"
    );
    play(&mut recorded, &first, 3);
    assert!(recorded.record_narration(line(2)));
    let loaded = read_replay(replays.path(), recorded.id()).expect("the file reads back");
    assert_eq!(loaded.narrations.get(&3), Some(&line(2)));
    // Reviewing, the battle narrates nothing new.
    let second = runtime(&assets, &source);
    let mut replay = Timeline::open(&second, loaded, source).expect("opens");
    assert!(!replay.record_narration(line(3)));
}

#[test]
fn recording_caps_in_memory_steps_and_checkpoints_while_preserving_step_zero() {
    use crate::replay::{MAX_RECORDED_CHECKPOINTS, MAX_RECORDED_STEPS};

    let (assets, replays) = (
        duel_assets(),
        tempfile::tempdir().expect("temporary folder"),
    );
    let source = source(replays.path());
    let runtime = runtime(&assets, &source);
    let mut timeline = Timeline::begin(&runtime, source).expect("recording");
    play(&mut timeline, &runtime, 1);

    let mut recording = timeline.recording().clone();
    let template_step = recording.steps[0].clone();
    let template_cp = recording.checkpoints[&0].clone();

    let total_steps = (MAX_RECORDED_STEPS + 50) as u32;
    for step_num in 2..=total_steps {
        let mut next = template_step.clone();
        next.step = step_num;
        recording.push_step(next);
    }
    assert_eq!(recording.steps.len(), MAX_RECORDED_STEPS);
    assert_eq!(recording.end(), total_steps);
    assert!(recording.find_step(1).is_none(), "oldest step evicted");
    assert_eq!(
        recording.find_step(total_steps).map(|s| s.step),
        Some(total_steps)
    );

    let total_cps = (MAX_RECORDED_CHECKPOINTS + 50) as u32;
    for cp_step in 1..=total_cps {
        recording.insert_checkpoint(cp_step, template_cp.clone());
    }
    assert_eq!(recording.checkpoints.len(), MAX_RECORDED_CHECKPOINTS);
    assert!(
        recording.checkpoints.contains_key(&0),
        "opening checkpoint at step 0 must always be preserved"
    );
    assert!(recording.checkpoints.contains_key(&total_cps));
}
