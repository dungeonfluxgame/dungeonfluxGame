//! The battle host's benchmark (planning/optimization.md): plays one battle on a level's voxel
//! floor with the game's heroes, recorded as the host records it, and times what one paced tick,
//! one TV poll and one phone poll cost, with their sizes.
//!
//! ```text
//! cargo run -p df-battle-host --example battle_bench -- <levels dir> <assets dir> <party dir> \
//!     <level id> <replays dir> [ticks]
//! ```
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use df_battle_host::catalog::LevelCatalog;
use df_battle_host::floor::FloorGrid;
use df_battle_host::hand::HandState;
use df_battle_host::hand::view::{HandContext, hand_view};
use df_battle_host::party::read_party;
use df_battle_host::replay::{ReplaySource, Timeline};
use df_battle_host::scene::grid_fit_for;
use df_battle_host::view::{ViewContext, battle_view};
use df_battle_script::{BattleConfig, BattleGrid, BattleRuntime};

/// The ticks played when no count is given: a whole battle, almost always.
const DEFAULT_TICKS: usize = 400;

/// Milliseconds per sample of one measured operation.
#[derive(Default)]
struct Samples(Vec<f64>);

impl Samples {
    fn time<T>(&mut self, work: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let value = work();
        self.0.push(started.elapsed().as_secs_f64() * 1000.0);
        value
    }

    fn line(&mut self, name: &str) -> String {
        self.0.sort_by(f64::total_cmp);
        let at = |share: f64| {
            let index = ((self.0.len() as f64 - 1.0) * share).round() as usize;
            self.0.get(index).copied().unwrap_or(0.0)
        };
        let total: f64 = self.0.iter().sum();
        format!(
            "{name:<22} n={:<4} p50={:>8.3} p95={:>8.3} max={:>8.3} mean={:>8.3} ms",
            self.0.len(),
            at(0.5),
            at(0.95),
            at(1.0),
            total / self.0.len().max(1) as f64
        )
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [levels, assets, party, level, replays, rest @ ..] = arguments.as_slice() else {
        return Err(
            "usage: battle_bench <levels> <assets> <party> <level> <replays> [ticks]".into(),
        );
    };
    let ticks: usize = rest
        .first()
        .map_or(Ok(DEFAULT_TICKS), |text| text.parse())?;
    let assets = PathBuf::from(assets);
    let catalog = LevelCatalog::load(&PathBuf::from(levels))?;
    let voxel = |file: &str| std::fs::read(catalog.file_path(level, file).ok()?).ok();
    let (Some(json), Some(bin)) = (voxel("scene.voxel.json"), voxel("scene.voxel.bin")) else {
        return Err(format!("level {level} has no voxel files").into());
    };
    let fit = grid_fit_for(&assets, level).0;
    let floor = Arc::new(FloorGrid::from_voxels(&json, &bin, &fit)?);
    let party = read_party(&PathBuf::from(party))?;
    let source = ReplaySource {
        level: level.clone(),
        scene: level.clone(),
        seed: 1,
        preset: None,
        party: party.clone(),
        directory: PathBuf::from(replays),
    };
    let started = Instant::now();
    let runtime = BattleRuntime::new(BattleConfig {
        assets_root: assets.clone(),
        seed: 1,
        grid: Arc::clone(&floor) as Arc<dyn BattleGrid>,
        level_id: level.clone(),
        scene_id: level.clone(),
        preset: None,
        party,
    })?;
    let mut timeline = Timeline::begin(&runtime, source)?;
    println!(
        "start                  {:.1} ms",
        started.elapsed().as_secs_f64() * 1000.0
    );

    let mut tick = Samples::default();
    let mut turn_start_tick = Samples::default();
    let mut command = Samples::default();
    let mut snapshot_time = Samples::default();
    let mut view_build = Samples::default();
    let mut view_json = Samples::default();
    let mut hand_read = Samples::default();
    let mut hand_build = Samples::default();
    let mut hand_json = Samples::default();
    let mut revision = Samples::default();
    let (mut view_bytes, mut hand_bytes) = (Vec::new(), Vec::new());
    let mut played = 0;
    for _ in 0..ticks {
        let turns_before = timeline.recording().checkpoints.len();
        let started = Instant::now();
        let advance = timeline.advance(&runtime)?;
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        if timeline.recording().checkpoints.len() > turns_before {
            turn_start_tick.0.push(elapsed);
        } else {
            tick.0.push(elapsed);
        }
        played += 1;
        command.time(|| runtime.resource("battle.state"))?;
        let snapshot = snapshot_time.time(|| runtime.snapshot())?;
        let view = view_build.time(|| {
            battle_view(
                &snapshot,
                ViewContext {
                    level,
                    grid: floor.view(),
                    floor: Some(&floor),
                    paused: false,
                    tick_ms: 1200,
                    scene: None,
                    scene_problems: Vec::new(),
                    data_failures: Vec::new(),
                },
            )
        });
        view_bytes.push(view_json.time(|| serde_json::to_vec(&view))?.len());
        let state = hand_read.time(|| HandState::read(&runtime))?;
        let hero = view
            .combatants
            .first()
            .map(|combatant| combatant.id.clone());
        let hand = hand_build.time(|| {
            hand_view(
                &snapshot,
                &state,
                &HandContext {
                    level,
                    hero: hero.as_deref(),
                    reviewing: false,
                    opening: false,
                },
            )
        });
        hand_bytes.push(hand_json.time(|| serde_json::to_vec(&hand))?.len());
        if advance.error.is_some() || view.phase == "ended" {
            println!(
                "stopped after {played} ticks: phase={} error={:?}",
                view.phase, advance.error
            );
            break;
        }
    }
    revision.time(|| runtime.script_revision())?;
    let checkpoint = runtime.checkpoint()?;
    let checkpoint_bytes = serde_json::to_vec(&checkpoint)?.len();
    let mean = |sizes: &[usize]| sizes.iter().sum::<usize>() / sizes.len().max(1);
    println!(
        "ticks played           {played}, turns {}",
        timeline.recording().checkpoints.len()
    );
    for line in [
        tick.line("tick (no turn start)"),
        turn_start_tick.line("tick (turn start)"),
        command.line("empty command"),
        snapshot_time.line("snapshot"),
        view_build.line("battle_view build"),
        view_json.line("battle_view json"),
        hand_read.line("hand state read"),
        hand_build.line("hand_view build"),
        hand_json.line("hand_view json"),
        revision.line("script_revision"),
    ] {
        println!("{line}");
    }
    println!(
        "battle_view bytes      mean={} max={}",
        mean(&view_bytes),
        view_bytes.iter().max().unwrap_or(&0)
    );
    println!(
        "hand_view bytes        mean={} max={}",
        mean(&hand_bytes),
        hand_bytes.iter().max().unwrap_or(&0)
    );
    println!("checkpoint bytes       {checkpoint_bytes}");
    Ok(())
}
