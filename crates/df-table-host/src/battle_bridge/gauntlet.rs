//! Live Lua feed event translation and single/multi-wave combat gauntlet runner integrated with
//! Narrative Engine v2.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use df_battle_script::{
    BattleConfig, BattleError, BattleRuntime, FeedEvent, FlatGrid, HeroBattleState,
    extract_hero_states,
};
use df_narrative::{
    CombatEventDigest, CombatFeedEvent, CombatMomentKind, CombatNarrativeBeat, GauntletSummary,
    GauntletWave,
};

use crate::persona::story::{Story, check_story_coherence};

use super::ashen_crown::ashen_crown_gauntlet;
use super::sync::{TabletopHeroSync, apply_battle_state_to_tabletop, hero_state_from_tabletop};

/// Maximum ticks per wave before guarding against a runaway battle.
const MAX_TICKS_PER_WAVE: usize = 2_500;

static BATTLE_BRIDGE_LOGGING_ENABLED: AtomicBool = AtomicBool::new(true);

/// Updates the live runtime flag for `tabletop.battle_bridge_logging`.
pub(crate) fn set_battle_bridge_logging_enabled(enabled: bool) {
    BATTLE_BRIDGE_LOGGING_ENABLED.store(enabled, Ordering::Relaxed);
}

fn record_battle_bridge_audit(line: String) {
    if BATTLE_BRIDGE_LOGGING_ENABLED.load(Ordering::Relaxed) {
        df_observe::record_audit_line("BATTLE_BRIDGE", line);
    }
}

/// Result of running one wave with bidirectional tabletop-battle hero state synchronization.
#[derive(Debug, Clone)]
pub struct SyncedWaveResult {
    pub wave: WaveRunResult,
    pub hero_states_after: Vec<HeroBattleState>,
    pub party_after: Vec<TabletopHeroSync>,
}

/// Result of running one wave of a combat gauntlet through `df-battle-script`.
#[derive(Debug, Clone)]
pub struct WaveRunResult {
    pub wave_index: usize,
    pub title: String,
    pub preset_id: String,
    pub winner: String,
    pub reason: String,
    pub rounds: u32,
    pub ticks: usize,
    pub surviving_heroes: usize,
    pub beats: Vec<CombatNarrativeBeat>,
}

/// Complete report of a multi-wave combat gauntlet integrated with Narrative Engine v2.
#[derive(Debug, Clone)]
pub struct GauntletRunReport {
    pub story: Story,
    pub summary: GauntletSummary,
    pub waves: Vec<WaveRunResult>,
    pub chronicle: Vec<String>,
}

/// Translates one raw Lua [`FeedEvent`] emitted by `df-battle-script` into a typed
/// [`CombatFeedEvent`] consumed by [`CombatEventDigest`].
pub fn translate_feed_event(event: &FeedEvent, round: u32) -> CombatFeedEvent {
    let payload = &event.payload;
    let str_field = |key: &str| payload.get(key).and_then(Value::as_str).map(str::to_owned);
    let int_field = |key: &str| payload.get(key).and_then(Value::as_i64).unwrap_or(0) as i32;
    let bool_field = |key: &str| payload.get(key).and_then(Value::as_bool).unwrap_or(false);

    match event.name.as_str() {
        "damage" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "damage".to_owned(),
            actor: str_field("attacker").or_else(|| str_field("source")),
            target: str_field("who").or_else(|| str_field("target")),
            ability: str_field("feature")
                .or_else(|| str_field("spell"))
                .or_else(|| str_field("attack"))
                .or_else(|| str_field("action"))
                .or_else(|| str_field("source")),
            damage: int_field("total").max(int_field("amount")),
            critical: bool_field("critical"),
            ..Default::default()
        },
        "condition_added" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "condition".to_owned(),
            actor: str_field("source").or_else(|| str_field("attacker")),
            target: str_field("who").or_else(|| str_field("target")),
            ability: str_field("source").or_else(|| str_field("feature")),
            condition: str_field("condition"),
            ..Default::default()
        },
        "condition_removed" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "condition_removed".to_owned(),
            actor: None,
            target: str_field("who").or_else(|| str_field("target")),
            condition: str_field("condition"),
            ..Default::default()
        },
        "healed" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "heal".to_owned(),
            actor: str_field("source").or_else(|| str_field("healer")),
            target: str_field("who").or_else(|| str_field("target")),
            ability: str_field("source").or_else(|| str_field("spell")),
            healed: int_field("amount").max(int_field("healed")),
            ..Default::default()
        },
        "dropped" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "down".to_owned(),
            actor: str_field("attacker"),
            target: str_field("who"),
            ..Default::default()
        },
        "died" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "death".to_owned(),
            actor: str_field("attacker"),
            target: str_field("who"),
            reason: str_field("reason"),
            ..Default::default()
        },
        "attack_roll" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "attack".to_owned(),
            actor: str_field("attacker").or_else(|| str_field("who")),
            target: str_field("target"),
            ability: str_field("attack").or_else(|| str_field("weapon")),
            critical: bool_field("critical"),
            ..Default::default()
        },
        "battle_end" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "battle_end".to_owned(),
            winner: str_field("winner"),
            reason: str_field("reason"),
            ..Default::default()
        },
        other => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: other.to_owned(),
            actor: str_field("who").or_else(|| str_field("attacker")),
            target: str_field("target"),
            ability: str_field("spell")
                .or_else(|| str_field("feature"))
                .or_else(|| str_field("action"))
                .or_else(|| Some(other.to_owned())),
            damage: int_field("total").max(int_field("amount")),
            healed: int_field("healed"),
            critical: bool_field("critical"),
            ..Default::default()
        },
    }
}

/// Runs a single [`GauntletWave`] through the real Lua combat engine (`df-battle-script`),
/// translating every live `FeedEvent` into [`CombatNarrativeBeat`]s and updating `story.steering`.
pub fn run_gauntlet_wave(
    assets_root: &Path,
    seed: u64,
    wave: &GauntletWave,
    story: &mut Story,
) -> Result<WaveRunResult, BattleError> {
    run_gauntlet_wave_synced(assets_root, seed, wave, story, &[]).map(|synced| synced.wave)
}

/// Runs a single [`GauntletWave`] with bidirectional tabletop-battle hero state sync: injects
/// `party_before` into the battle ECS before tick 1 and extracts post-battle HP, temporary HP,
/// spell/Pact slots, ammunition, Exhaustion, active Concentration, and costly materials on exit.
pub fn run_gauntlet_wave_synced(
    assets_root: &Path,
    seed: u64,
    wave: &GauntletWave,
    story: &mut Story,
    party_before: &[TabletopHeroSync],
) -> Result<SyncedWaveResult, BattleError> {
    // Plant any foreshadowed surprises anchored to this wave's scene before combat starts.
    let foreshadow_ids: Vec<String> =
        df_narrative::foreshadow_surprises_at(&story.surprises, &story.steering, &wave.scene_id)
            .into_iter()
            .map(|s| s.id.clone())
            .collect();
    for id in foreshadow_ids {
        story.steering.mark_surprise_foreshadowed(&id);
    }
    story.steering.mark_encounter_triggered(&wave.preset_id);
    record_battle_bridge_audit(format!(
        "BATTLE_BRIDGE wave_started wave={} preset={} scene={}",
        wave.wave_index + 1,
        wave.preset_id,
        wave.scene_id,
    ));

    let config = BattleConfig {
        assets_root: assets_root.to_path_buf(),
        seed,
        grid: Arc::new(FlatGrid::new(18, 16)),
        level_id: format!("gauntlet_wave_{}", wave.wave_index + 1),
        scene_id: wave.scene_id.clone(),
        preset: Some(wave.preset_id.clone()),
        party: Vec::new(),
    };
    let runtime = BattleRuntime::new(config)?;
    if !party_before.is_empty() {
        let initial_states: Vec<HeroBattleState> =
            party_before.iter().map(hero_state_from_tabletop).collect();
        let _ = runtime.sync_hero_states(&initial_states)?;
    }
    let mut digest = CombatEventDigest::new(wave.wave_index);
    let mut beats = vec![CombatNarrativeBeat {
        wave_index: wave.wave_index,
        round: 1,
        kind: CombatMomentKind::WaveOpening,
        actor: Some(wave.boss_name.clone()),
        target: None,
        combo_name: None,
        headline: format!("{} — {}", wave.title, wave.opening_beat),
        tactical_note: format!("{}: \"{}\"", wave.boss_name, wave.boss_taunt),
        tension_delta: 10,
    }];
    story.steering.bump_tension(10);

    let mut last_seq = 0u64;
    let mut ticks = 0usize;
    let mut current_round = 1u32;
    let mut winner = String::from("none");

    while ticks < MAX_TICKS_PER_WAVE {
        runtime.tick()?;
        ticks += 1;
        let snap = runtime.snapshot()?;
        if let Some(turn) = &snap.turn
            && let Some(r) = turn.get("round").and_then(Value::as_u64)
        {
            current_round = r as u32;
        }
        for event in &snap.feed {
            if event.seq <= last_seq {
                continue;
            }
            last_seq = event.seq;
            let typed = translate_feed_event(event, current_round);
            let emitted = digest.ingest(&typed, wave, &story.surprises, &mut story.steering);
            beats.extend(emitted);
        }
        if let Some(state) = &snap.state
            && state.get("phase").and_then(Value::as_str) == Some("ended")
        {
            winner = state
                .get("winner")
                .and_then(Value::as_str)
                .unwrap_or("none")
                .to_owned();
            let reason = state
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("ended")
                .to_owned();
            // Emit synthetic battle_end beat if Lua logged battle_end via host.log rather than
            // host.event so narrative steering always closes the wave cleanly.
            if !beats.iter().any(|b| {
                matches!(
                    b.kind,
                    CombatMomentKind::WaveCleared | CombatMomentKind::Tpk
                )
            }) {
                let end_event = CombatFeedEvent {
                    seq: last_seq + 1,
                    round: current_round,
                    kind: "battle_end".to_owned(),
                    winner: Some(winner.clone()),
                    reason: Some(reason.clone()),
                    ..Default::default()
                };
                beats.extend(digest.ingest(
                    &end_event,
                    wave,
                    &story.surprises,
                    &mut story.steering,
                ));
            }
            let surviving_heroes = snap
                .combatants
                .iter()
                .filter(|c| {
                    let info = c.components.get("Combatant");
                    let is_hero =
                        info.and_then(|v| v.get("side")).and_then(Value::as_str) == Some("heroes");
                    let is_token =
                        info.and_then(|v| v.get("token")).and_then(Value::as_bool) == Some(true);
                    let hp = c
                        .components
                        .get("Health")
                        .and_then(|v| v.get("hp"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    is_hero && !is_token && hp > 0
                })
                .count();
            record_battle_bridge_audit(format!(
                "BATTLE_BRIDGE wave_ended wave={} preset={} winner={} reason={} rounds={} \
                 ticks={} survivors={}",
                wave.wave_index + 1,
                wave.preset_id,
                winner,
                reason,
                current_round,
                ticks,
                surviving_heroes,
            ));
            let hero_states_after = extract_hero_states(&snap);
            let party_after = merge_synced_party(party_before, &hero_states_after);
            return Ok(SyncedWaveResult {
                wave: WaveRunResult {
                    wave_index: wave.wave_index,
                    title: wave.title.clone(),
                    preset_id: wave.preset_id.clone(),
                    winner,
                    reason,
                    rounds: current_round,
                    ticks,
                    surviving_heroes,
                    beats,
                },
                hero_states_after,
                party_after,
            });
        }
    }

    let final_snap = runtime.snapshot()?;
    let hero_states_after = extract_hero_states(&final_snap);
    let party_after = merge_synced_party(party_before, &hero_states_after);
    record_battle_bridge_audit(format!(
        "BATTLE_BRIDGE wave_ended wave={} preset={} winner={} reason=tick_cap rounds={} \
         ticks={} survivors=0",
        wave.wave_index + 1,
        wave.preset_id,
        winner,
        current_round,
        ticks,
    ));
    Ok(SyncedWaveResult {
        wave: WaveRunResult {
            wave_index: wave.wave_index,
            title: wave.title.clone(),
            preset_id: wave.preset_id.clone(),
            winner,
            reason: "tick_cap".to_owned(),
            rounds: current_round,
            ticks,
            surviving_heroes: 0,
            beats,
        },
        hero_states_after,
        party_after,
    })
}

fn merge_synced_party(
    party_before: &[TabletopHeroSync],
    states_after: &[HeroBattleState],
) -> Vec<TabletopHeroSync> {
    party_before
        .iter()
        .map(|before| {
            states_after
                .iter()
                .find(|after| after.hero_id == before.hero_id)
                .map_or_else(
                    || before.clone(),
                    |after| apply_battle_state_to_tabletop(before, after),
                )
        })
        .collect()
}

/// Runs the entire 5-wave *Crucible of the Ashen Crown* gauntlet, validating the Narrative Engine
/// v2 story coherence first, driving every wave through `df-battle-script`, and building a full
/// tactical + narrative chronicle.
pub fn run_ashen_crown_gauntlet(
    assets_root: &Path,
    base_seed: u64,
) -> Result<GauntletRunReport, String> {
    let (mut story, waves) = ashen_crown_gauntlet();
    check_story_coherence(&story).map_err(|e| format!("story coherence failed: {e}"))?;
    record_battle_bridge_audit(format!(
        "BATTLE_BRIDGE gauntlet_started waves={} seed={base_seed}",
        waves.len()
    ));

    let mut summary = GauntletSummary::default();
    let mut wave_results = Vec::new();
    let mut chronicle = Vec::new();
    let mut all_cleared = true;

    chronicle.push(format!("=== {} ===", story.title));
    chronicle.push(story.hook.clone());

    for wave in &waves {
        let seed = base_seed.wrapping_add((wave.wave_index as u64 + 1) * 97);
        let result = run_gauntlet_wave(assets_root, seed, wave, &mut story)
            .map_err(|e| format!("wave {} failed: {e}", wave.wave_index + 1))?;
        let cleared = result.winner == "heroes";
        summary.record_wave(result.rounds, cleared, &result.beats, &story.steering);
        chronicle.push(format!(
            "\n--- {} (preset={}, rounds={}, ticks={}, winner={}, survivors={}/4) ---",
            result.title,
            result.preset_id,
            result.rounds,
            result.ticks,
            result.winner,
            result.surviving_heroes
        ));
        for beat in &result.beats {
            chronicle.push(format!("  [R{}] {}", beat.round, beat.headline));
        }
        wave_results.push(result);
        if !cleared {
            all_cleared = false;
            break;
        }
    }
    summary.survived_all = all_cleared;
    record_battle_bridge_audit(format!(
        "BATTLE_BRIDGE gauntlet_ended waves_attempted={} survived_all={} total_rounds={} \
         kills={}",
        summary.waves_attempted, summary.survived_all, summary.total_rounds, summary.kills,
    ));

    Ok(GauntletRunReport {
        story,
        summary,
        waves: wave_results,
        chronicle,
    })
}
