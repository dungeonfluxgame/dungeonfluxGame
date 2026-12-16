//! Coalesced `BattleView` JSON serialization cache, `HandView` projection, and combatant visual
//! resolution shared across HTTP polling and gRPC streaming watchers.
use std::sync::Arc;
use std::sync::atomic::Ordering;

use df_battlefield::wire::{CombatantVisual, custom_model_address, standee_address};

use crate::arena::Arena;
use crate::scene::manifests_fingerprint;
use crate::view::{ViewContext, battle_view};

use super::host::{BattleHost, BattleHostError};

/// Cache key for one level's serialized `BattleView`: tied to the running arena's unique id,
/// its per-arena revision, host-level config/gauntlet revision, audio toggle, and scene manifest
/// stat fingerprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BattleViewCacheKey {
    arena_id: u64,
    arena_revision: u64,
    host_revision: u64,
    audio_enabled: bool,
    fog_of_war: bool,
    scene_fingerprint: u64,
}

/// Summary fields logged by `GET /battle/state/{level}` without re-parsing the cached JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BattleViewLogSummary {
    pub(crate) phase: String,
    pub(crate) round: u32,
    pub(crate) active: Option<String>,
    pub(crate) combatants: usize,
    pub(crate) feed_seq: u64,
    pub(crate) script_error: bool,
    pub(crate) reload_error: bool,
}

pub(super) struct CachedBattleView {
    key: BattleViewCacheKey,
    etag: String,
    json: Arc<Vec<u8>>,
    summary: BattleViewLogSummary,
}

pub(super) type LevelViewCacheSlot = Arc<tokio::sync::Mutex<Option<CachedBattleView>>>;

/// Why serializing a shared `WatchBattle` snapshot failed.
#[derive(Debug)]
pub(crate) enum WatchJsonError {
    Host(BattleHostError),
    Serialize(serde_json::Error),
}

impl BattleHost {
    /// Returns the per-level cache slot for `level` without holding the outer map lock across
    /// any `.await`.
    fn level_view_cache_slot(&self, level: &str) -> LevelViewCacheSlot {
        let mut map = self
            .battle_view_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(
            map.entry(level.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(None))),
        )
    }

    /// Returns the cached serialized `BattleView` JSON and log summary for `level`, coalescing
    /// concurrent HTTP and gRPC `WatchBattle` readers on the same battle revision into one
    /// snapshot build and JSON serialization without blocking other levels.
    pub(crate) async fn cached_battle_json(
        &self,
        level: &str,
        allow_spawn: bool,
    ) -> Result<(Arc<Vec<u8>>, BattleViewLogSummary), WatchJsonError> {
        let (json, summary, _etag) = self
            .cached_battle_json_with_etag(level, allow_spawn)
            .await?;
        Ok((json, summary))
    }

    pub(super) async fn cached_battle_json_with_etag(
        &self,
        level: &str,
        allow_spawn: bool,
    ) -> Result<(Arc<Vec<u8>>, BattleViewLogSummary, String), WatchJsonError> {
        let arena = self
            .arena_for_read(level, allow_spawn)
            .await
            .map_err(WatchJsonError::Host)?;
        let key = BattleViewCacheKey {
            arena_id: arena.id(),
            arena_revision: arena.revision(),
            host_revision: self.host_revision.load(Ordering::Acquire),
            audio_enabled: self.toggles.is_enabled("audio_enabled"),
            fog_of_war: self.toggles.is_enabled("fog_of_war"),
            scene_fingerprint: manifests_fingerprint(&self.settings.assets_directory),
        };
        let slot = self.level_view_cache_slot(level);
        let mut cached = slot.lock().await;
        let previous_capacity = match cached.as_ref() {
            Some(entry) if entry.key == key => {
                return Ok((
                    Arc::clone(&entry.json),
                    entry.summary.clone(),
                    entry.etag.clone(),
                ));
            }
            Some(entry) => entry.json.len(),
            None => 4096,
        };
        let view = self
            .build_battle_view_for_arena(level, &arena)
            .await
            .map_err(WatchJsonError::Host)?;
        let summary = BattleViewLogSummary {
            phase: view.phase.clone(),
            round: view.round,
            active: view.active.clone(),
            combatants: view.combatants.len(),
            feed_seq: view.feed.last().map_or(0, |line| line.seq),
            script_error: view.script_error.is_some(),
            reload_error: view.reload.error.is_some(),
        };
        let etag = format!(
            "\"b-{}-{}-{}-{}-{}-{:016x}\"",
            key.arena_id,
            key.arena_revision,
            key.host_revision,
            u8::from(key.audio_enabled),
            u8::from(key.fog_of_war),
            key.scene_fingerprint,
        );
        let mut encoded = Vec::with_capacity(previous_capacity);
        serde_json::to_writer(&mut encoded, &view).map_err(WatchJsonError::Serialize)?;
        let shared = Arc::new(encoded);
        *cached = Some(CachedBattleView {
            key,
            etag: etag.clone(),
            json: Arc::clone(&shared),
            summary: summary.clone(),
        });
        Ok((shared, summary, etag))
    }

    pub(super) fn should_log_state_served(
        &self,
        level: &str,
        summary: &BattleViewLogSummary,
    ) -> bool {
        let mut guard = self
            .last_state_served
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.get(level) == Some(summary) {
            return false;
        }
        guard.insert(level.to_owned(), summary.clone());
        true
    }

    /// Returns the serialized `BattleView` JSON for `(level, _version)`, coalescing concurrent
    /// `WatchBattle` fan-out subscribers on the same battle revision into one build and
    /// serialization.
    pub(crate) async fn watch_battle_json(
        &self,
        level: &str,
        _version: u64,
        allow_spawn: bool,
    ) -> Result<Arc<Vec<u8>>, WatchJsonError> {
        self.cached_battle_json(level, allow_spawn)
            .await
            .map(|(json, _)| json)
    }

    async fn build_battle_view_for_arena(
        &self,
        level: &str,
        arena: &Arc<Arena>,
    ) -> Result<df_battlefield::wire::BattleView, BattleHostError> {
        let (snapshot, waiting_on) = arena
            .snapshot_and_waiting()
            .await
            .map_err(BattleHostError::Battle)?;
        let Some(floor) = self.floors.get(level) else {
            return Err(BattleHostError::UnknownLevel);
        };
        let (scene, scene_problems) = self.scene(level).await;
        let mut view = battle_view(
            &snapshot,
            ViewContext {
                level,
                grid: floor.view(),
                floor: Some(floor),
                paused: arena.paused(),
                tick_ms: arena.tick_ms(),
                scene,
                scene_problems,
                data_failures: arena.data_failures(&snapshot),
            },
        );
        view.music = if self.toggles.is_enabled("audio_enabled") {
            arena.music(&snapshot)
        } else {
            None
        };
        if self.toggles.is_enabled("fog_of_war") {
            arena.apply_visibility(floor, &mut view);
        }
        view.waiting_on = waiting_on;
        self.apply_combatant_visuals(level, arena, &mut view.combatants);
        view.dice_rolls = arena.dice_rolls_shared(Arc::clone(&snapshot), &view).await;
        view.opening = arena.opening(&view.dice_rolls);
        view.narration = arena.narration();
        {
            let book = self.gauntlets.lock().await;
            if let Some(session) = book.get(level) {
                let wave = session.wave();
                view.gauntlet = Some(df_battlefield::wire::GauntletHudView {
                    wave_number: session.current_wave + 1,
                    total_waves: session.waves.len(),
                    wave_title: wave.title.clone(),
                    boss_name: wave.boss_name.clone(),
                    tension: session.story.steering.tension,
                });
            }
        }
        if let Some(finisher) = self.finisher() {
            let place = self
                .catalog
                .level(level)
                .map_or(level, |entry| entry.entry.name.as_str());
            finisher.observe(
                level,
                &snapshot,
                &view.combatants,
                view.scene.as_ref(),
                place,
            );
        }
        Ok(view)
    }

    /// Builds the `HandView` for `level` and optional `hero` (reused by both HTTP
    /// `GET /battle/hand/{level}` and gRPC `BattleService.WatchHand`).
    pub(crate) async fn build_hand_view(
        &self,
        level: &str,
        hero: Option<String>,
        allow_spawn: bool,
    ) -> Result<df_battle_hand::wire::HandView, BattleHostError> {
        let arena = self.arena_for_read(level, allow_spawn).await?;
        let mut answer = arena
            .hand(hero, None)
            .await
            .map_err(BattleHostError::Battle)?;
        answer.view.next_wave = self.next_wave_offer(level, &answer.view).await;
        self.apply_hand_visuals(level, &arena, &mut answer.view);
        Ok(answer.view)
    }

    /// Resolves the effective [`CombatantVisual`] for `(level, combatant_id)`, combining launch
    /// visuals with any cached `$0` keyed standee in [`Self::standees`] or custom Mixamo `.glb`
    /// model in [`Self::custom_models`].
    pub(crate) fn resolved_visual(
        &self,
        level: &str,
        arena: &Arena,
        combatant_id: &str,
    ) -> Option<CombatantVisual> {
        let mut visual = arena
            .visuals()
            .get(combatant_id)
            .cloned()
            .unwrap_or_default();
        if visual.standee_url.is_none() && self.standees.has(level, combatant_id) {
            visual.standee_url = Some(standee_address(level, combatant_id));
        }
        if visual.model_url.is_none() && self.custom_models.has(level, combatant_id) {
            visual.model_url = Some(custom_model_address(level, combatant_id));
        }
        if !visual.is_empty() {
            Some(visual)
        } else {
            None
        }
    }

    fn apply_combatant_visuals(
        &self,
        level: &str,
        arena: &Arena,
        combatants: &mut [df_battlefield::wire::CombatantView],
    ) {
        for combatant in combatants {
            let stats_loadout = combatant
                .visual
                .as_mut()
                .and_then(|existing| existing.loadout.take());
            let mut resolved = self.resolved_visual(level, arena, &combatant.id);
            if let Some(loadout) = stats_loadout {
                match &mut resolved {
                    Some(visual) if visual.loadout.is_none() => visual.loadout = Some(loadout),
                    Some(_) => {}
                    None => {
                        resolved = Some(CombatantVisual {
                            loadout: Some(loadout),
                            ..CombatantVisual::default()
                        });
                    }
                }
            }
            combatant.visual = resolved;
        }
    }

    /// Populates custom hero/NPC portrait, standee, 3D model, and animation profile metadata on a
    /// [`df_battle_hand::wire::HandView`].
    pub(crate) fn apply_hand_visuals(
        &self,
        level: &str,
        arena: &Arena,
        view: &mut df_battle_hand::wire::HandView,
    ) {
        let to_hand = |visual: CombatantVisual| df_battle_hand::wire::CombatantVisual {
            portrait_url: visual.portrait_url,
            standee_url: visual.standee_url,
            visual_condition: visual.visual_condition,
            model_url: visual.model_url,
            class_id: visual.class_id,
            species_id: visual.species_id,
            anim_style: visual.anim_style,
            loadout: visual
                .loadout
                .map(|loadout| df_battle_hand::wire::WeaponLoadout {
                    main_hand: loadout.main_hand,
                    off_hand: loadout.off_hand,
                    ranged: loadout.ranged,
                    focus: loadout.focus,
                    versatile_two_handed: loadout.versatile_two_handed,
                }),
        };
        for hero in &mut view.heroes {
            hero.visual = self.resolved_visual(level, arena, &hero.id).map(to_hand);
        }
        for entry in &mut view.turn_order {
            entry.visual = self.resolved_visual(level, arena, &entry.id).map(to_hand);
        }
        if let Some(sheet) = view.sheet.as_mut() {
            sheet.visual = self.resolved_visual(level, arena, &sheet.id).map(to_hand);
            view.visual = sheet.visual.clone();
        }
    }
}
