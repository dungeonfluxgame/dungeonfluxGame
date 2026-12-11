use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use df_battle_script::BattleSnapshot;
use df_battlefield::wire::{MusicPhase, MusicView};
use df_tempo::cue::{CueMoment, Momentum, RecentImpulse, wanted};

use crate::tempo::BattleMusic;
use crate::tempo::compose::{
    ComposeFuture, ComposeSkip, Composer, LEDGER_FILE, MusicComposer, MusicLedger,
};
use crate::tempo::limits::{MINIMUM_COMPOSE_INTERVAL_MS, MUSIC_TABLE_FILE};
use crate::tempo::table::{MusicTable, tempo_phase};

/// The battle assets folder of this checkout.
fn assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle")
}

fn table() -> MusicTable {
    MusicTable::read(&assets().join(MUSIC_TABLE_FILE)).expect("the battle music table reads")
}

/// A scripted fight: two heroes against a boss and a goblin, its feed and its state.
struct Fight {
    hit_points: BTreeMap<&'static str, i64>,
    feed: Vec<Value>,
    seq: u64,
    phase: &'static str,
    winner: Option<&'static str>,
}

const FIGHTERS: [(&str, &str, i64); 4] = [
    ("vex", "heroes", 20),
    ("lyra", "heroes", 20),
    ("ogre", "enemies", 60),
    ("goblin", "enemies", 10),
];

impl Fight {
    fn new() -> Self {
        Self {
            hit_points: FIGHTERS.iter().map(|(id, _, max)| (*id, *max)).collect(),
            feed: Vec::new(),
            seq: 0,
            phase: "setup",
            winner: None,
        }
    }

    fn event(&mut self, name: &str, payload: Value) {
        self.seq += 1;
        self.feed
            .push(json!({ "seq": self.seq, "name": name, "payload": payload }));
    }

    fn start(&mut self) {
        self.phase = "running";
        self.event("battle_start", json!({}));
    }

    fn damage(&mut self, target: &'static str, total: i64) {
        let before = self.hit_points[target];
        let after = (before - total).max(0);
        self.hit_points.insert(target, after);
        self.event(
            "damage",
            json!({ "target": target, "total": total, "hp_before": before, "hp_after": after }),
        );
    }

    fn heal(&mut self, who: &'static str, amount: i64) {
        let maximum = FIGHTERS
            .iter()
            .find(|(id, _, _)| *id == who)
            .map_or(0, |f| f.2);
        let after = (self.hit_points[who] + amount).min(maximum);
        self.hit_points.insert(who, after);
        self.event("healed", json!({ "who": who, "amount": amount }));
    }

    fn end(&mut self, winner: &'static str) {
        self.phase = "ended";
        self.winner = Some(winner);
    }

    fn snapshot(&self) -> BattleSnapshot {
        let combatants: Vec<Value> = FIGHTERS
            .iter()
            .enumerate()
            .map(|(index, (id, side, max))| {
                json!({
                    "entity": format!("{index}v1"),
                    "components": {
                        "Combatant": { "id": id, "name": id, "side": side, "kind": "x",
                            "size": "medium" },
                        "Position": { "col": index, "row": 0 },
                        "Health": { "hp": self.hit_points[id], "max": max, "temp": 0 },
                    }
                })
            })
            .collect();
        let first = self.feed.len().saturating_sub(64);
        serde_json::from_value(json!({
            "grid": { "cols": 6, "rows": 4, "blocked": [] },
            "combatants": combatants,
            "turn": { "round": 1, "order": [], "active": null },
            "state": { "phase": self.phase, "winner": self.winner },
            "feed": self.feed[first..],
            "reload": { "count": 0, "error": null },
            "script_error": null,
        }))
        .expect("a snapshot")
    }
}

/// What the music did, one entry per observation.
#[derive(Default)]
struct Timeline {
    /// (ms, profile) at each cue change.
    cues: Vec<(u64, String)>,
    /// (ms, phase) at each phase change.
    phases: Vec<(u64, MusicPhase)>,
    stingers: Vec<(u64, String)>,
    last_stinger_seq: u64,
}

impl Timeline {
    fn note(&mut self, at_ms: u64, view: &MusicView) {
        let profile = view.cue.as_ref().map(|cue| cue.profile.clone());
        if let Some(profile) = profile
            && self.cues.last().is_none_or(|(_, last)| *last != profile)
        {
            self.cues.push((at_ms, profile));
        }
        if self
            .phases
            .last()
            .is_none_or(|(_, last)| *last != view.phase)
        {
            self.phases.push((at_ms, view.phase));
        }
        for stinger in &view.stingers {
            if stinger.seq > self.last_stinger_seq {
                self.last_stinger_seq = stinger.seq;
                self.stingers.push((at_ms, stinger.kind.clone()));
            }
        }
    }

    fn profiles(&self) -> Vec<&str> {
        self.cues
            .iter()
            .map(|(_, profile)| profile.as_str())
            .collect()
    }
}

/// Observes `fight` every 1.2 s from `from_ms` for `ticks` ticks, running `act` before each.
fn play(
    music: &mut BattleMusic,
    fight: &mut Fight,
    timeline: &mut Timeline,
    from_ms: u64,
    ticks: u64,
    mut act: impl FnMut(u64, &mut Fight),
) -> u64 {
    let mut now = from_ms;
    for tick in 0..ticks {
        act(tick, fight);
        let view = {
            music.observe(&fight.snapshot(), now, &[]);
            music.view(now)
        };
        timeline.note(now, &view);
        now += 1200;
    }
    now
}

#[test]
fn the_battle_music_table_reads_and_names_existing_files() {
    let table = table();
    let directory = assets().join("audio");
    for track in &table.tracks {
        let path = table.track_file(&directory, &track.id).expect("a file");
        assert!(path.is_file(), "missing {}", path.display());
    }
    assert!(
        table
            .profiles
            .iter()
            .any(|profile| profile.compose.is_some())
    );
}

#[test]
fn each_phase_wants_its_cue() {
    let table = table();
    let conditions = table.conditions();
    let base = table.base_index();
    let id = |phase: MusicPhase, recent: &[RecentImpulse]| {
        let moment = CueMoment {
            now_ms: 10_000,
            phase: tempo_phase(phase),
            intensity: 500,
            momentum: Momentum::Stable,
            recent,
        };
        table.profiles[wanted(&conditions, base, &moment)]
            .id
            .clone()
    };
    assert_eq!(id(MusicPhase::Calm, &[]), "calm");
    assert_eq!(id(MusicPhase::Build, &[]), "tension");
    assert_eq!(id(MusicPhase::Anticipation, &[]), "tension");
    assert_eq!(id(MusicPhase::Peak, &[]), "combat");
    assert_eq!(id(MusicPhase::Release, &[]), "release");
    let won = [RecentImpulse {
        kind: "victory".to_owned(),
        at_ms: 9_000,
    }];
    assert_eq!(id(MusicPhase::Peak, &won), "victory");
}

#[test]
fn the_tempo_rises_with_the_fight_and_falls_when_it_is_won() {
    let mut fight = Fight::new();
    let mut music = BattleMusic::new("level", "barn", table(), 0).expect("music");
    let mut timeline = Timeline::default();
    // Sizing up.
    let mut now = play(&mut music, &mut fight, &mut timeline, 0, 5, |_, _| {});
    // The fight: the ogre wears the heroes down, a hero falls.
    now = play(
        &mut music,
        &mut fight,
        &mut timeline,
        now,
        40,
        |tick, fight| {
            if tick == 0 {
                fight.start();
            }
            if tick % 4 == 1 {
                fight.damage("lyra", 2);
            }
            if tick % 4 == 3 && tick > 8 {
                fight.damage("vex", 3);
            }
            if tick % 3 == 2 {
                fight.damage("ogre", 4);
            }
        },
    );
    // The heroes rally and win.
    now = play(
        &mut music,
        &mut fight,
        &mut timeline,
        now,
        10,
        |tick, fight| {
            fight.damage("ogre", 8);
            if tick == 2 {
                fight.damage("goblin", 10);
            }
            if tick == 9 {
                fight.damage("ogre", 60);
                fight.end("heroes");
            }
        },
    );
    play(&mut music, &mut fight, &mut timeline, now, 80, |_, _| {});
    let phases: Vec<MusicPhase> = timeline.phases.iter().map(|(_, phase)| *phase).collect();
    assert!(phases.contains(&MusicPhase::Peak), "phases {phases:?}");
    assert_eq!(phases.first(), Some(&MusicPhase::Calm));
    assert_eq!(
        timeline.profiles(),
        ["calm", "tension", "combat", "victory"],
        "cues {:?}",
        timeline.cues
    );
    // The dwell: no cue is replaced before it played its minimum, but the outcome's.
    for pair in timeline.cues.windows(2) {
        assert!(
            pair[1].1 == "victory" || pair[1].0 - pair[0].0 >= 15_000,
            "cues {:?}",
            timeline.cues
        );
    }
    let stingers: Vec<&str> = timeline
        .stingers
        .iter()
        .map(|(_, kind)| kind.as_str())
        .collect();
    assert_eq!(stingers.first(), Some(&"battle_start"));
    assert_eq!(
        stingers.iter().filter(|kind| **kind == "victory").count(),
        1,
        "stingers {stingers:?}"
    );
    // The victory cue does not wait behind the fight's music.
    let won_at = timeline
        .stingers
        .iter()
        .find(|(_, kind)| kind == "victory")
        .map(|(at, _)| *at);
    assert_eq!(timeline.cues.last().map(|(at, _)| *at), won_at);
    // Settled after the win: the tempo released and fell back toward rest.
    let view = music.view(now + 96_000);
    assert!(view.intensity < 0.3, "intensity {}", view.intensity);
}

#[test]
fn a_wobbling_fight_does_not_flap_the_music() {
    let mut fight = Fight::new();
    let mut music = BattleMusic::new("level", "church", table(), 0).expect("music");
    let mut timeline = Timeline::default();
    let now = play(
        &mut music,
        &mut fight,
        &mut timeline,
        0,
        30,
        |tick, fight| {
            if tick == 0 {
                fight.start();
            }
            if tick % 5 == 0 {
                fight.damage("ogre", 2);
            }
        },
    );
    let settled = timeline.cues.len();
    // Two minutes of a hero hit and healed back, again and again.
    play(
        &mut music,
        &mut fight,
        &mut timeline,
        now,
        100,
        |tick, fight| {
            if tick % 2 == 0 {
                fight.damage("lyra", 3);
            } else {
                fight.heal("lyra", 3);
            }
        },
    );
    assert_eq!(timeline.cues.len(), settled, "cues {:?}", timeline.cues);
    let phase_changes = timeline.phases.iter().filter(|(at, _)| *at >= now).count();
    assert!(phase_changes <= 1, "phases {:?}", timeline.phases);
}

#[test]
fn a_rewound_battle_starts_a_new_epoch_and_never_replays_stingers() {
    let mut fight = Fight::new();
    let mut music = BattleMusic::new("level", "barn", table(), 0).expect("music");
    fight.start();
    music.observe(&fight.snapshot(), 1_000, &[]);
    let first = music.view(1_000);
    assert_eq!(first.stingers.len(), 1);
    // The same events heard again fire nothing new.
    music.observe(&fight.snapshot(), 2_000, &[]);
    assert_eq!(music.view(2_000).stingers, {
        let mut aged = first.stingers.clone();
        aged[0].age_ms = 1_000;
        aged
    });
    // A restart counts its feed from 1 again.
    music.observe(&Fight::new().snapshot(), 3_000, &[]);
    let rewound = music.view(3_000);
    assert!(rewound.epoch > first.epoch);
    assert!(rewound.stingers.is_empty());
    assert_eq!(rewound.cue.map(|cue| cue.seq), Some(1));
}

/// A composer that counts its calls.
#[derive(Default)]
struct CountingComposer {
    calls: AtomicUsize,
}

impl Composer for CountingComposer {
    fn compose<'a>(&'a self, _: &'a str, _: u32, _: Duration) -> ComposeFuture<'a> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(b"ID3 fake".to_vec()) })
    }
}

#[tokio::test]
async fn the_budget_allows_one_composition_per_window_across_restarts() {
    let folder = tempfile::tempdir().expect("a folder");
    let counting = Arc::new(CountingComposer::default());
    let composer = MusicComposer::new(
        true,
        folder.path().to_path_buf(),
        Some(Arc::clone(&counting) as Arc<dyn Composer>),
    );
    let start = 1_800_000_000_000;
    let job = composer
        .reserve("combat", "a prompt", 45_714, start)
        .expect("the window is open");
    let track = composer.run(job, start).await.expect("composed");
    assert_eq!(counting.calls.load(Ordering::SeqCst), 1);
    assert!(folder.path().join(format!("{}.mp3", track.id)).is_file());
    assert_eq!(
        composer.track_file(&track.id),
        Some(folder.path().join(format!("{}.mp3", track.id)))
    );
    let ten_minutes = 10 * 60 * 1000;
    assert_eq!(
        composer.reserve("tension", "a prompt", 45_714, start + ten_minutes),
        Err(ComposeSkip::Budget {
            next_allowed_in_ms: MINIMUM_COMPOSE_INTERVAL_MS - ten_minutes
        })
    );
    // A restarted host reads the same ledger and its pool.
    let restarted = MusicComposer::new(
        true,
        folder.path().to_path_buf(),
        Some(Arc::clone(&counting) as Arc<dyn Composer>),
    );
    assert_eq!(restarted.composed(), vec![track]);
    assert!(matches!(
        restarted.reserve("tension", "a prompt", 45_714, start + ten_minutes),
        Err(ComposeSkip::Budget { .. })
    ));
    // A clock set back keeps the window closed.
    assert!(matches!(
        restarted.reserve("tension", "a prompt", 45_714, start - 1),
        Err(ComposeSkip::Budget { .. })
    ));
    assert!(
        restarted
            .reserve(
                "tension",
                "a prompt",
                45_714,
                start + MINIMUM_COMPOSE_INTERVAL_MS
            )
            .is_ok()
    );
    let ledger = MusicLedger::read(&folder.path().join(LEDGER_FILE)).expect("a ledger");
    assert_eq!(ledger.calls, 2);
    assert_eq!(counting.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn nothing_is_composed_when_composition_is_off_or_has_no_composer() {
    let folder = tempfile::tempdir().expect("a folder");
    let counting = Arc::new(CountingComposer::default());
    let off = MusicComposer::new(
        false,
        folder.path().to_path_buf(),
        Some(Arc::clone(&counting) as Arc<dyn Composer>),
    );
    assert_eq!(
        off.reserve("combat", "a prompt", 45_714, 1),
        Err(ComposeSkip::Disabled)
    );
    let keyless = MusicComposer::new(true, folder.path().to_path_buf(), None);
    assert_eq!(
        keyless.reserve("combat", "a prompt", 45_714, 1),
        Err(ComposeSkip::NoComposer)
    );
    assert_eq!(counting.calls.load(Ordering::SeqCst), 0);
    assert!(!folder.path().join(LEDGER_FILE).exists());
}

#[test]
fn a_composed_track_joins_its_cue_pool() {
    let music = BattleMusic::new("level", "barn", table(), 0).expect("music");
    let wish = music.compose_wish().expect("a composable cue");
    assert_eq!(wish.0, "combat");
    assert_eq!(wish.2, 45_714);
}

#[test]
fn an_outcome_cue_does_not_wait_for_the_dwell() {
    let mut fight = Fight::new();
    let mut music = BattleMusic::new("level", "barn", table(), 0).expect("music");
    let mut timeline = Timeline::default();
    let now = play(
        &mut music,
        &mut fight,
        &mut timeline,
        0,
        4,
        |tick, fight| {
            if tick == 0 {
                fight.start();
            }
        },
    );
    // The fight's cue has only just started when it is won.
    play(
        &mut music,
        &mut fight,
        &mut timeline,
        now,
        3,
        |tick, fight| {
            if tick == 1 {
                fight.damage("ogre", 60);
                fight.damage("goblin", 10);
                fight.end("heroes");
            }
        },
    );
    let cues = &timeline.cues;
    assert_eq!(timeline.profiles(), ["tension", "victory"], "cues {cues:?}");
    assert!(cues[1].0 - cues[0].0 < 15_000, "cues {cues:?}");
}

#[tokio::test]
async fn battle_music_composer_bills_spend_ledger_and_blocks_drained_pool() {
    use df_commerce::margin::ModelKind;

    use crate::spend::{BattlePoolBudget, BattleSpendLedger};
    use crate::tempo::compose::ComposeCause;

    let folder = tempfile::tempdir().expect("folder");
    let counting = Arc::new(CountingComposer::default());
    let ledger = Arc::new(BattleSpendLedger::new());
    ledger.update_pool_budget(
        "church",
        BattlePoolBudget {
            enforced: true,
            available_micro_usd: 1_000_000,
            profit_margin_bps: Some(2_000),
            synced_through_id: None,
        },
    );
    let composer = MusicComposer::new(
        true,
        folder.path().to_path_buf(),
        Some(Arc::clone(&counting) as Arc<dyn Composer>),
    )
    .with_spend_ledger(Arc::clone(&ledger));

    // 30s music = 300_000 supplier @ 20% = 360_000 billed.
    let job = composer
        .reserve("combat", "heroic strings", 30_000, 1_000)
        .expect("reserved");
    composer
        .run_for_level("church", job, 1_000)
        .await
        .expect("composed");
    let spend = ledger.records_for_level("church");
    assert_eq!(spend.records.len(), 1);
    assert_eq!(spend.records[0].kind, ModelKind::Music);
    assert_eq!(spend.records[0].supplier_micro_usd, 300_000);
    assert_eq!(spend.records[0].billed_micro_usd, 360_000);
    assert_eq!(spend.pending_count, 0);

    // Drained pool refuses BEFORE calling ElevenLabs composer.
    ledger.update_pool_budget(
        "church",
        BattlePoolBudget {
            enforced: true,
            available_micro_usd: 10_000,
            profit_margin_bps: Some(2_000),
            synced_through_id: Some(spend.records[0].id),
        },
    );
    let calls_before = counting.calls.load(Ordering::SeqCst);
    let job2 = composer
        .reserve(
            "tension",
            "tense cello",
            30_000,
            1_000 + MINIMUM_COMPOSE_INTERVAL_MS,
        )
        .expect("reserved window");
    let err = composer
        .run_for_level("church", job2, 1_000 + MINIMUM_COMPOSE_INTERVAL_MS)
        .await
        .expect_err("drained pool must block music compose");
    assert_eq!(err.cause, ComposeCause::Capacity);
    assert_eq!(counting.calls.load(Ordering::SeqCst), calls_before);
}

#[test]
fn a_peak_on_the_last_blow_does_not_start_the_fight_music() {
    let mut fight = Fight::new();
    let mut music = BattleMusic::new("level", "barn", table(), 0).expect("music");
    let mut timeline = Timeline::default();
    let now = play(
        &mut music,
        &mut fight,
        &mut timeline,
        0,
        20,
        |tick, fight| {
            if tick == 0 {
                fight.start();
            }
        },
    );
    // Both heroes fall on one tick and the fight is lost on the next.
    play(
        &mut music,
        &mut fight,
        &mut timeline,
        now,
        3,
        |tick, fight| {
            if tick == 0 {
                fight.damage("vex", 20);
                fight.damage("lyra", 20);
            }
            if tick == 1 {
                fight.end("enemies");
            }
        },
    );
    assert!(
        timeline
            .phases
            .iter()
            .any(|(_, phase)| *phase == MusicPhase::Peak),
        "phases {:?}",
        timeline.phases
    );
    assert_eq!(
        timeline.profiles(),
        ["tension", "defeat"],
        "cues {:?}",
        timeline.cues
    );
}

#[test]
fn a_stinger_and_the_cue_it_brings_mark_the_event_whose_dice_they_wait_for() {
    let mut fight = Fight::new();
    let mut music = BattleMusic::new("level", "barn", table(), 0).expect("music");
    fight.start();
    music.observe(&fight.snapshot(), 1000, &[]);
    // A hit, then the blow that fells Vex, then the goblin's turn: heard in one read.
    fight.damage("lyra", 2);
    fight.damage("vex", 20);
    let felled = fight.seq;
    fight.event("turn_start", json!({ "who": "goblin" }));
    music.observe(&fight.snapshot(), 2000, &[]);
    let view = music.view(2000);
    let down = view
        .stingers
        .iter()
        .find(|stinger| stinger.kind == "hero_down")
        .expect("a hero_down stinger");
    assert_eq!(
        down.at_seq, felled,
        "the page plays it once the die that fells Vex lands, not the newest event's"
    );
    let start = view
        .stingers
        .iter()
        .find(|stinger| stinger.kind == "battle_start")
        .expect("the opening stinger");
    assert_eq!(start.at_seq, 1);
    let cue = view.cue.expect("a cue");
    assert!(cue.at_seq <= fight.seq);
}

#[test]
fn music_table_rejects_traversal_absolute_curdir_and_backslash_music_directories() {
    use crate::tempo::table::{MusicTableError, TableCause};

    let raw = std::fs::read_to_string(assets().join(MUSIC_TABLE_FILE)).expect("music.json");
    let mut base: Value = serde_json::from_str(&raw).expect("valid json");

    for bad in [
        "",
        "/etc",
        "../secret",
        "../../etc",
        "../../../etc/passwd",
        "./music",
        "tracks/../secret",
        "tracks\\sub",
        "C:/Windows/System32",
        "music\n/bad",
    ] {
        base["music_directory"] = json!(bad);
        let bytes = serde_json::to_vec(&base).expect("encode");
        assert!(
            matches!(
                MusicTable::from_json(&bytes),
                Err(MusicTableError::Invalid {
                    cause: TableCause::InvalidMusicDirectory
                })
            ),
            "music_directory={bad:?} must be rejected"
        );
    }

    for good in ["music", "tracks/battle", "../../music"] {
        base["music_directory"] = json!(good);
        let bytes = serde_json::to_vec(&base).expect("encode");
        assert!(
            MusicTable::from_json(&bytes).is_ok(),
            "music_directory={good:?} must be accepted"
        );
    }
}
