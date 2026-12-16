//! Tabletop hero vitals/inventory synchronization and `df-battle-host` spend/pool budget sync.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use df_battle_script::HeroBattleState;

use crate::battle_bridge::{
    BagSyncResources, TabletopHeroSync, extract_bag_resources, hero_state_from_tabletop,
    inventory_consumptions_from_battle, vitals_changes_from_battle,
};
use crate::spend::SpendCharge;
use crate::state::AppState;
use crate::world::inventory::{InventoryChange, InventoryError};

use super::BATTLE_SEAT_GRANT_HEADER;
use super::http::{
    BattleHeroStatesPayload, BattlePoolBudgetPayload, BattleSpendPayload, http_exchange,
};
use super::lifecycle::{host_grant_header, next_operation_id};

const BATTLE_SPEND_SYNC_FILE: &str = "battle_spend_sync.json";
pub(super) const MAX_SPEND_WATERMARK_LEVELS: usize = 128;
const MAX_BILLED_SPEND_IDS_PER_LEVEL: usize = 1_024;
/// Interval between post-battle spend drain polls when a last-foe finisher or narration clip is
/// still in flight after combat ends.
const POST_BATTLE_SPEND_DRAIN_INTERVAL: Duration = Duration::from_secs(2);
/// Maximum post-battle spend drain polls (`90 * 2s = 180s`, covering a full Fal finisher deadline).
const POST_BATTLE_SPEND_DRAIN_TICKS: usize = 90;

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedBattleSpendSync {
    #[serde(default)]
    high_water_by_level: BTreeMap<String, u64>,
}

#[derive(Debug, Clone)]
pub(super) struct TrackedHeroSync {
    hero_num: u64,
    hero_id: String,
    bag_before: Option<BagSyncResources>,
}

pub(super) fn parse_hero_numeric_id(hero_id: &str) -> Option<u64> {
    hero_id.strip_prefix("hero-")?.parse::<u64>().ok()
}

/// Hydrates live tabletop [`HeroVitals`] and [`BagView`] for `hero_id` into a [`HeroBattleState`]
/// payload plus tracking metadata for post-battle write-back.
pub(super) async fn hydrate_hero_sync(
    app: &AppState,
    hero_id: &str,
) -> Option<(HeroBattleState, TrackedHeroSync)> {
    let hero_num = parse_hero_numeric_id(hero_id)?;
    let vitals = crate::creation::hero_vitals(app, hero_num)
        .await
        .ok()
        .flatten()?;
    let bag_before = match crate::world::inventory::bag_view(app, hero_id).await {
        Ok(bag) => {
            let items = crate::world::inventory::inventory_of(app, hero_id);
            Some(extract_bag_resources(&bag, &items))
        }
        Err(_) => None,
    };
    let (ammunition, material_components) = match &bag_before {
        Some(res) => (
            res.ammunition.clone(),
            Some(res.material_components.clone()),
        ),
        None => (BTreeMap::new(), Some(BTreeMap::new())),
    };
    let sync = TabletopHeroSync {
        hero_id: hero_id.to_owned(),
        vitals,
        ammunition,
        material_components,
    };
    let state = hero_state_from_tabletop(&sync);
    Some((
        state,
        TrackedHeroSync {
            hero_num,
            hero_id: hero_id.to_owned(),
            bag_before,
        },
    ))
}

/// Applies post-battle [`HeroBattleState`] deltas (HP, Temporary HP, spell/Pact slots, Exhaustion,
/// Concentration, ammunition, and consumed costly materials) back to tabletop vitals and
/// inventories via `creation::apply_vitals` and `world::inventory`.
pub(super) async fn sync_battle_results_to_tabletop(
    app: &AppState,
    tracked: &[TrackedHeroSync],
    final_states: &[HeroBattleState],
) {
    for hero in tracked {
        let Some(after) = final_states.iter().find(|s| s.hero_id == hero.hero_id) else {
            continue;
        };
        if let Ok(Some(before_vitals)) = crate::creation::hero_vitals(app, hero.hero_num).await {
            for change in vitals_changes_from_battle(&before_vitals, after) {
                let _ = crate::creation::apply_vitals(app, hero.hero_num, change).await;
            }
        }
        if let Some(bag_before) = &hero.bag_before {
            let consumptions = inventory_consumptions_from_battle(bag_before, after);
            for (item, count) in consumptions {
                let consume = InventoryChange::Consume {
                    item: item.clone(),
                    count,
                    why: "expended in tactical battle".to_owned(),
                };
                if let Err(InventoryError::KeptItem { .. }) =
                    crate::world::inventory::change_own(app, &hero.hero_id, consume, (None, None))
                {
                    let remove = InventoryChange::Remove {
                        item,
                        count,
                        why: "expended in tactical battle".to_owned(),
                    };
                    let _ = crate::world::inventory::change_own(
                        app,
                        &hero.hero_id,
                        remove,
                        (None, None),
                    );
                }
            }
        }
    }
}

pub(super) async fn fetch_final_hero_states(
    app: &AppState,
    battle_url: &str,
    level: &str,
) -> Vec<HeroBattleState> {
    let host_grant = host_grant_header(app, level);
    let grant_header = host_grant
        .as_deref()
        .map(|token| (BATTLE_SEAT_GRANT_HEADER, token));
    for path in [
        format!("/battle/hero-states/{level}"),
        format!("/dev/battle/hero-states/{level}"),
    ] {
        if let Ok((status, body)) =
            http_exchange(battle_url, "GET", &path, None, grant_header).await
            && (200..300).contains(&status)
            && let Ok(parsed) = serde_json::from_str::<BattleHeroStatesPayload>(&body)
        {
            return parsed.hero_states;
        }
    }
    Vec::new()
}

/// Pushes the live customer session pool balance, enforcement state, and dynamic profit margin to
/// `df-battle-host` via `POST /battle/pool/{level}` with a signed `*host` grant so battle AI calls
/// refuse pre-call when the pool is exhausted.
pub(super) async fn push_battle_pool_budget(
    app: &AppState,
    battle_url: &str,
    level: &str,
    synced_through_id: Option<u64>,
) {
    let summary = app.spend().summary();
    let deficit = app.spend().pool_deficit_micro_usd();
    let reserved = app.spend().reserved_micro_usd();
    let available_micro_usd = if deficit > 0 {
        0
    } else {
        summary.pool_balance_micro_usd.saturating_sub(reserved)
    };
    let payload = BattlePoolBudgetPayload {
        enforced: summary.enforced,
        available_micro_usd,
        profit_margin_bps: Some(summary.profit_margin_bps),
        synced_through_id,
    };
    let Ok(body) = serde_json::to_vec(&payload) else {
        return;
    };
    let grant = host_grant_header(app, level);
    let path = format!("/battle/pool/{level}");
    let header = grant
        .as_deref()
        .map(|token| (BATTLE_SEAT_GRANT_HEADER, token));
    let _ = http_exchange(battle_url, "POST", &path, Some(&body), header).await;
}

/// Polls `GET /battle/spend/{level}` on `df-battle-host` with a signed `*host` grant and deducts
/// any newly completed paid battle AI charges (finisher video, narration LLM & TTS, battle music)
/// from the customer session pool ledger.
///
/// Idempotent across repeated calls sharing `billed_ids`: each record `id` is billed at most once
/// at the actual model that executed plus the live profit margin.
#[cfg(test)]
pub(super) async fn sync_battle_video_spend(
    app: &AppState,
    battle_url: &str,
    level: &str,
    billed_ids: &mut BTreeSet<u64>,
) -> usize {
    sync_battle_spend_with_pending(app, battle_url, level, billed_ids)
        .await
        .0
}

fn battle_spend_sync_path(app: &AppState) -> std::path::PathBuf {
    app.players_dir().join(BATTLE_SPEND_SYNC_FILE)
}

pub(super) async fn load_spend_watermarks_once(app: &AppState) {
    if app.battle_session().lock_inner().spend_watermarks_loaded {
        return;
    }
    let path = battle_spend_sync_path(app);
    let loaded = crate::blocking::run_blocking(
        move || {
            let Ok(bytes) = std::fs::read(&path) else {
                return Ok::<_, ()>(BTreeMap::new());
            };
            let parsed = serde_json::from_slice::<PersistedBattleSpendSync>(&bytes)
                .map(|sync| sync.high_water_by_level)
                .unwrap_or_default();
            Ok(parsed)
        },
        (),
    )
    .await
    .unwrap_or_default();
    let mut guard = app.battle_session().lock_inner();
    for (level, id) in loaded {
        if id == 0 {
            continue;
        }
        let entry = guard.spend_watermarks.entry(level).or_insert(0);
        *entry = (*entry).max(id);
    }
    while guard.spend_watermarks.len() > MAX_SPEND_WATERMARK_LEVELS {
        let Some(oldest) = guard.spend_watermarks.keys().next().cloned() else {
            break;
        };
        guard.spend_watermarks.remove(&oldest);
    }
    guard.spend_watermarks_loaded = true;
}

async fn persist_spend_watermarks(app: &AppState, watermarks: BTreeMap<String, u64>) {
    let path = battle_spend_sync_path(app);
    let Ok(bytes) = serde_json::to_vec_pretty(&PersistedBattleSpendSync {
        high_water_by_level: watermarks,
    }) else {
        return;
    };
    let seq = next_operation_id();
    let _ = crate::blocking::run_blocking(
        move || {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let tmp = path.with_extension(format!("json.tmp.{}.{seq}", std::process::id()));
            if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, &path).is_err() {
                let _ = std::fs::write(&path, &bytes);
                let _ = std::fs::remove_file(&tmp);
            }
            Ok::<_, ()>(())
        },
        (),
    )
    .await;
}

fn bound_billed_spend_ids(billed_ids: &mut BTreeSet<u64>) {
    while billed_ids.len() > MAX_BILLED_SPEND_IDS_PER_LEVEL {
        let Some(&smallest) = billed_ids.iter().next() else {
            break;
        };
        billed_ids.remove(&smallest);
    }
}

/// Like [`sync_battle_video_spend`], also returning `pending_count` (in-flight paid battle AI
/// jobs still running on `df-battle-host`) and refreshing `df-battle-host`'s synced pool budget.
pub(super) async fn sync_battle_spend_with_pending(
    app: &AppState,
    battle_url: &str,
    level: &str,
    billed_ids: &mut BTreeSet<u64>,
) -> (usize, usize) {
    load_spend_watermarks_once(app).await;
    let persisted_high_water = app.battle_session().spend_watermark(level);
    let after_id = billed_ids
        .iter()
        .next_back()
        .copied()
        .unwrap_or(0)
        .max(persisted_high_water);
    let grant = host_grant_header(app, level);
    let path = if after_id > 0 {
        format!("/battle/spend/{level}?after_id={after_id}")
    } else {
        format!("/battle/spend/{level}")
    };
    let header = grant
        .as_deref()
        .map(|token| (BATTLE_SEAT_GRANT_HEADER, token));
    let Ok((status, body)) = http_exchange(battle_url, "GET", &path, None, header).await else {
        return (0, 0);
    };
    if !(200..300).contains(&status) {
        return (0, 0);
    }
    let Ok(payload) = serde_json::from_str::<BattleSpendPayload>(&body) else {
        return (0, 0);
    };
    let mut billed_count = 0usize;
    let mut highest_seen_id = (after_id > 0).then_some(after_id);
    for item in payload.records {
        highest_seen_id = Some(highest_seen_id.map_or(item.id, |prev| prev.max(item.id)));
        if item.id <= persisted_high_water || !billed_ids.insert(item.id) {
            continue;
        }
        if item.supplier_micro_usd == 0 {
            continue;
        }
        let (entry, remaining) = app.spend().record_call(SpendCharge {
            kind: item.kind,
            provider: item.provider,
            model: item.model,
            supplier_micro_usd: item.supplier_micro_usd,
            seat: None,
        });
        billed_count += 1;
        app.record_line_and_echo(format!(
            "BATTLE spend_billed level={level} id={} kind={} tier={} model={} fallback_from={} \
             supplier_micro_usd={} margin_bps={} billed_micro_usd={} pool_balance_micro_usd={}",
            item.id,
            entry.kind.key(),
            item.tier,
            entry.model,
            item.fallback_from.as_deref().unwrap_or("none"),
            entry.supplier_micro_usd,
            entry.margin_bps,
            entry.billed_micro_usd,
            remaining,
        ));
    }
    bound_billed_spend_ids(billed_ids);
    if let Some(highest) = highest_seen_id
        && let Some(snapshot) = app.battle_session().advance_spend_watermark(level, highest)
    {
        persist_spend_watermarks(app, snapshot).await;
    }
    push_battle_pool_budget(app, battle_url, level, highest_seen_id).await;
    (billed_count, payload.pending_count)
}

pub(super) async fn sync_battle_spend_shared(
    app: &AppState,
    battle_url: &str,
    level: &str,
    billed_ids: &Arc<Mutex<BTreeSet<u64>>>,
) -> (usize, usize) {
    // Serialize spend polls per session so watch_battle_until_end and finish_battle cannot
    // concurrently debit the same record id.
    let _sync_guard = app.battle_session().spend_sync_lock().lock().await;
    let mut snapshot_ids = billed_ids.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let result = sync_battle_spend_with_pending(app, battle_url, level, &mut snapshot_ids).await;
    let mut guard = billed_ids.lock().unwrap_or_else(|e| e.into_inner());
    guard.extend(snapshot_ids);
    bound_billed_spend_ids(&mut guard);
    result
}

pub(super) fn spawn_post_battle_spend_drainer(
    app: &Arc<AppState>,
    battle_url: String,
    level: String,
    billed_ids: Arc<Mutex<BTreeSet<u64>>>,
) {
    let app_drain = Arc::clone(app);
    let handle = tokio::spawn(async move {
        for _ in 0..POST_BATTLE_SPEND_DRAIN_TICKS {
            tokio::time::sleep(POST_BATTLE_SPEND_DRAIN_INTERVAL).await;
            let (_, pending) =
                sync_battle_spend_shared(&app_drain, &battle_url, &level, &billed_ids).await;
            if pending == 0 {
                break;
            }
        }
    })
    .abort_handle();
    let mut guard = app.battle_session().lock_inner();
    if let Some(previous) = guard.spend_drainer.replace(handle) {
        previous.abort();
    }
}
