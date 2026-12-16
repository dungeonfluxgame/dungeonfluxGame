//! End-of-battle watcher, teardown (`finish_battle`), narrative aftermath commitment, and
//! chronicle narration formatting.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use df_playground::overlay::{Edit, Glyph};
use df_playground::scene::SceneChange;

use crate::state::AppState;

use super::BATTLE_SEAT_GRANT_HEADER;
use super::http::{BattleSnapshot, http_exchange_with_etag};
use super::lifecycle::{
    BattleStatusReply, BattleSummary, HeroBattleHp, host_grant_header, now_epoch_ms,
};
use super::sync::{
    TrackedHeroSync, fetch_final_hero_states, spawn_post_battle_spend_drainer,
    sync_battle_results_to_tabletop, sync_battle_spend_shared,
};

const WATCH_POLL_INTERVAL: Duration = Duration::from_millis(2_000);

fn format_battle_chronicle_beat(summary: &BattleSummary) -> String {
    let headline = match summary.winner.as_deref() {
        Some("heroes") => "Victory!",
        Some("enemies") => "Defeat",
        _ => "Draw",
    };
    let round_word = if summary.rounds == 1 {
        "round"
    } else {
        "rounds"
    };
    if summary.hero_hp.is_empty() {
        format!(
            "Battle ended ({headline}) after {} {round_word}.",
            summary.rounds
        )
    } else {
        let hp_list = summary
            .hero_hp
            .iter()
            .map(|hero| format!("{} {}/{} HP", hero.name, hero.hit_points, hero.maximum))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "Battle ended ({headline}) after {} {round_word} — {hp_list}.",
            summary.rounds
        )
    }
}

fn build_battle_aftermath(
    app: &AppState,
    result: &BattleSummary,
    seat_actors: &BTreeMap<u64, String>,
) -> crate::narrative::engine_v2::BattleAftermathInput {
    let victory = result
        .winner
        .as_deref()
        .map(|w| w.eq_ignore_ascii_case("heroes") || w.eq_ignore_ascii_case("party"))
        .unwrap_or_else(|| result.outcome.eq_ignore_ascii_case("victory"));
    let hero_wounds: Vec<crate::narrative::engine_v2::BattleHeroWound> = result
        .hero_hp
        .iter()
        .map(|hp| {
            let seat = seat_actors
                .iter()
                .find(|(_, actor)| actor.eq_ignore_ascii_case(&hp.id))
                .map_or(0, |(seat, _)| *seat);
            let condition = if hp.hit_points <= 0 {
                Some("unconscious and gravely wounded".to_owned())
            } else if hp.maximum > 0 && hp.hit_points.saturating_mul(2) <= hp.maximum {
                Some("bloodied and bruised from combat".to_owned())
            } else {
                None
            };
            crate::narrative::engine_v2::BattleHeroWound {
                seat,
                hero_id: Some(format!("hero:{seat}")),
                hero_name: hp.name.clone(),
                condition,
                hp_summary: Some(format!("{}/{} HP", hp.hit_points, hp.maximum)),
            }
        })
        .collect();
    let outcome_summary = format!(
        "Battle '{}' finished in {} round(s): outcome={} winner={}",
        result.encounter_id.as_deref().unwrap_or(&result.level),
        result.rounds,
        result.outcome,
        result.winner.as_deref().unwrap_or("none")
    );
    crate::narrative::engine_v2::BattleAftermathInput {
        encounter_id: result
            .encounter_id
            .clone()
            .unwrap_or_else(|| result.level.clone()),
        place_id: app
            .narrative()
            .atlas_snapshot()
            .map(|atlas| atlas.party_location)
            .unwrap_or_default(),
        outcome_summary,
        victory,
        npc_fates: Vec::new(),
        hero_wounds,
        room_state_changes: Vec::new(),
        loot_gained: Vec::new(),
        turn: 0,
        turn_seq: 0,
    }
}

/// Ends or aborts any active battle overlay and returns TV + phones to the tabletop scene,
/// flushing completed battle spend and draining any in-flight paid battle jobs (such as a
/// last-foe finisher video) into the session pool ledger.
pub async fn finish_battle(
    app: &Arc<AppState>,
    summary: Option<BattleSummary>,
) -> BattleStatusReply {
    let (active_for_spend, completed_summary) = {
        let mut guard = app.battle_session().lock_inner();
        if let Some(handle) = guard.watcher.take() {
            handle.abort();
        }
        let taken = guard.active.take().map(|active| {
            (
                active.upstream_url,
                active.battle.level,
                active.billed_spend_ids,
                active.seat_actors,
            )
        });
        let summary_copy = summary.clone();
        if let Some(result) = summary {
            guard.last_result = Some(result);
        }
        (taken, summary_copy)
    };
    let _ =
        crate::playground::apply_scene_changes(app, vec![SceneChange::ClearActiveBattle {}]).await;
    if app.playground().snapshot().controls.fixture.as_deref() == Some("battle_scene.json") {
        let _ = crate::playground::go_fixture(app, "painters_day.json").await;
    }
    if let Some(result) = completed_summary {
        let seat_actors = active_for_spend
            .as_ref()
            .map(|(_, _, _, actors)| actors.clone())
            .unwrap_or_default();
        let aftermath = build_battle_aftermath(app, &result, &seat_actors);
        match app.narrative().apply_battle_aftermath(app, &aftermath) {
            Ok(ids) => {
                app.record_line_and_echo(format!(
                    "NARRATIVE battle_aftermath_committed encounter={} facts={}",
                    aftermath.encounter_id,
                    ids.len()
                ));
            }
            Err(error) => {
                app.record_line_and_echo(format!(
                    "NARRATIVE battle_aftermath_failed encounter={} error={error}",
                    aftermath.encounter_id
                ));
            }
        }
    }
    if let Some((battle_url, level, billed_ids, _)) = active_for_spend {
        let (_, pending) = sync_battle_spend_shared(app, &battle_url, &level, &billed_ids).await;
        if pending > 0 {
            spawn_post_battle_spend_drainer(app, battle_url, level, billed_ids);
        }
    }
    app.battle_session().status()
}

pub(super) async fn watch_battle_until_end(
    app: Arc<AppState>,
    battle_url: String,
    level: String,
    encounter_id: Option<String>,
    tracked_heroes: Vec<TrackedHeroSync>,
    billed_ids: Arc<Mutex<BTreeSet<u64>>>,
) {
    let state_path = format!("/battle/state/{level}");
    let mut last_etag: Option<String> = None;
    loop {
        tokio::time::sleep(WATCH_POLL_INTERVAL).await;
        let _ = sync_battle_spend_shared(&app, &battle_url, &level, &billed_ids).await;
        let poll_grant = host_grant_header(&app, &level);
        let mut headers = Vec::with_capacity(2);
        if let Some(token) = poll_grant.as_deref() {
            headers.push((BATTLE_SEAT_GRANT_HEADER, token));
        }
        if let Some(etag) = last_etag.as_deref() {
            headers.push(("If-None-Match", etag));
        }
        let Ok((status, body, response_etag)) =
            http_exchange_with_etag(&battle_url, "GET", &state_path, None, &headers).await
        else {
            continue;
        };
        if status == 304 {
            continue;
        }
        if !(200..300).contains(&status) {
            continue;
        }
        if let Some(etag) = response_etag {
            last_etag = Some(etag);
        }
        let Ok(snapshot) = serde_json::from_str::<BattleSnapshot>(&body) else {
            continue;
        };
        if snapshot.phase != "ended" {
            continue;
        }
        let (_, pending_at_end) =
            sync_battle_spend_shared(&app, &battle_url, &level, &billed_ids).await;
        if !tracked_heroes.is_empty() {
            let final_states = fetch_final_hero_states(&app, &battle_url, &level).await;
            if !final_states.is_empty() {
                sync_battle_results_to_tabletop(&app, &tracked_heroes, &final_states).await;
            }
        }
        let outcome = match snapshot.winner.as_deref() {
            Some("heroes") => "won".to_owned(),
            Some("enemies") => "lost".to_owned(),
            Some(other) => other.to_owned(),
            None => "ended".to_owned(),
        };
        let hero_hp: Vec<HeroBattleHp> = snapshot
            .combatants
            .into_iter()
            .filter(|c| c.side == "heroes")
            .map(|c| HeroBattleHp {
                id: c.id,
                name: c.name,
                hit_points: c.hit_points,
                maximum: c.maximum,
            })
            .collect();
        let summary = BattleSummary {
            level: level.clone(),
            encounter_id: encounter_id.clone(),
            outcome: outcome.clone(),
            winner: snapshot.winner,
            rounds: snapshot.round,
            hero_hp,
            finished_at_ms: now_epoch_ms(),
        };
        let chronicle_beat = format_battle_chronicle_beat(&summary);

        // Mark encounter triggered in the stored story so it does not re-trigger.
        if let Some(enc_id) = encounter_id.as_deref() {
            let story_file = crate::persona::story::story_path(&app);
            let enc = enc_id.to_owned();
            let _ = crate::blocking::run_blocking(
                move || {
                    if let Ok(mut story) = crate::persona::story::read_story(&story_file) {
                        story.steering.mark_encounter_triggered(&enc);
                        let _ = crate::persona::story::write_story(&story_file, &story);
                    }
                    Ok::<_, ()>(())
                },
                (),
            )
            .await;
        }

        // Clear the active battle overlay on TV and phones and append the outcome chronicle beat
        // so both the Storyteller and players see the result on return to tabletop.
        {
            let mut guard = app.battle_session().lock_inner();
            guard.watcher = None;
            guard.active = None;
            guard.last_result = Some(summary);
        }
        app.seats().hear(None, &chronicle_beat);
        let _ = crate::playground::apply_scene_changes(
            &app,
            vec![
                SceneChange::ClearActiveBattle {},
                SceneChange::Narration {
                    text: Some(chronicle_beat.clone()),
                    speaker: Edit::Set("Storyteller".to_owned()),
                    badge: Edit::Set(Glyph::Star),
                    continue_label: Edit::Keep,
                    voice: None,
                    placement: None,
                    progress: Edit::Keep,
                },
            ],
        )
        .await;
        app.schedule_dm_narration_clear_with_bytes(
            None,
            None,
            crate::persona::routes::rest_of_narration(&chronicle_beat),
        );
        app.record_line_and_echo(format!(
            "BATTLE finished level={level} encounter={} outcome={outcome} rounds={}",
            encounter_id.as_deref().unwrap_or("-"),
            snapshot.round
        ));
        if pending_at_end > 0 {
            spawn_post_battle_spend_drainer(&app, battle_url, level, billed_ids);
        }
        break;
    }
}
