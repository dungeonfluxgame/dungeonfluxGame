//! Battle arena lifecycle methods on [`BattleHost`]: launching, starting, stopping, restarting,
//! replay loading, hero-state extraction, outcome/event queries, and party sheet management.
use std::sync::Arc;

use axum::http::HeaderMap;

use df_battle_script::{BattleConfig, BattleGrid, FeedEvent, HeroBattleState, extract_hero_states};
use df_battlefield::wire::SceneView;

use crate::arena::{Arena, ArenaError, LaunchInit};
use crate::party::read_party;
use crate::replay::{ReplayError, ReplaySource, read_replay};
use crate::scene::scene_for;
use crate::serve::log_party;

use super::helpers::{record, sanitize_log_token, trimmed_non_empty};
use super::host::{BattleHeroStatesView, BattleHost, BattleHostError, BattleOutcome};

impl BattleHost {
    /// Resolves `level` (or the active default level, or the first catalog level) and returns its
    /// running [`Arena`], starting it if needed.
    pub(crate) async fn ensure_level_arena(
        &self,
        level: Option<&str>,
    ) -> Result<(String, Arc<Arena>), String> {
        let id = trimmed_non_empty(level)
            .or_else(|| self.active_level())
            .or_else(|| self.catalog.list().levels.into_iter().next().map(|l| l.id))
            .ok_or_else(|| "no levels available".to_owned())?;
        let arena = self
            .arena(&id)
            .await
            .map_err(|error| format!("level {id}: {error:?}"))?;
        Ok((id, arena))
    }

    /// Returns the level ids that currently have a live arena.
    pub(crate) async fn running_level_ids(&self) -> Vec<String> {
        self.arenas.lock().await.keys().cloned().collect()
    }

    /// Loads a saved replay `id` onto `level`.
    pub(crate) async fn load_replay_by_id(
        &self,
        level: &str,
        id: &str,
    ) -> Result<Arc<Arena>, String> {
        self.load_replay(level, id)
            .await
            .map_err(|error| format!("{error:?}"))
    }

    /// Restarts `level` (if running) or all currently running arenas.
    pub(crate) async fn restart_running(&self, level: Option<&str>) -> Result<Vec<String>, String> {
        let targets = if let Some(id) = level.map(str::trim).filter(|id| !id.is_empty()) {
            let arena = self.arenas.lock().await.get(id).cloned();
            arena.into_iter().collect::<Vec<_>>()
        } else {
            self.arenas.lock().await.values().cloned().collect()
        };
        let mut restarted = Vec::with_capacity(targets.len());
        for arena in targets {
            let id = arena.level().to_owned();
            self.restart(&arena).await?;
            restarted.push(id);
        }
        Ok(restarted)
    }

    /// Starts `level`'s battle now with an explicit `preset` override and `party`'s hero sheets.
    pub async fn start_preset(
        &self,
        level: &str,
        preset: String,
        party: Vec<serde_json::Value>,
    ) -> Result<(), BattleHostError> {
        self.start_preset_with_states(level, preset, party, Vec::new())
            .await
    }

    /// Starts `level`'s battle with an explicit `preset` override, `party` hero sheets, and
    /// initial [`HeroBattleState`] resources applied before tick 1.
    pub async fn start_preset_with_states(
        &self,
        level: &str,
        preset: String,
        party: Vec<serde_json::Value>,
        hero_states: Vec<HeroBattleState>,
    ) -> Result<(), BattleHostError> {
        self.start_preset_with_states_and_claims(level, preset, party, hero_states, Vec::new())
            .await
            .map(|_| ())
    }

    /// Starts `level`'s battle with an explicit `preset` override, `party` hero sheets, initial
    /// [`HeroBattleState`] resources, and pre-claimed hero ids applied atomically before step 0.
    /// Returns how many spawned player heroes were pre-claimed.
    pub async fn start_preset_with_states_and_claims(
        &self,
        level: &str,
        preset: String,
        party: Vec<serde_json::Value>,
        hero_states: Vec<HeroBattleState>,
        claimed_heroes: Vec<String>,
    ) -> Result<usize, BattleHostError> {
        let init = LaunchInit {
            fresh_seed: true,
            hero_states,
            claimed_heroes,
            ..LaunchInit::default()
        };
        self.start_with_launch_init(level, Some(preset), party, init)
            .await
    }

    /// Starts `level`'s battle with full [`LaunchInit`] options (dynamic encounter roster,
    /// initial hero states, pre-claimed heroes, and custom combatant visuals).
    pub(crate) async fn start_with_launch_init(
        &self,
        level: &str,
        preset: Option<String>,
        party: Vec<serde_json::Value>,
        init: LaunchInit,
    ) -> Result<usize, BattleHostError> {
        let mut arenas = self.arenas.lock().await;
        let replaced = arenas.remove(level);
        let arena = self
            .launch_with_preset_and_init(level, preset, party, init)
            .await?;
        let claimed = arena.initial_claimed_count();
        arenas.insert(level.to_owned(), arena);
        drop(arenas);
        if let Some(replaced) = replaced {
            retire(replaced).await;
        }
        self.notify_state_changed();
        Ok(claimed)
    }

    /// Starts `level`'s battle now with `party`'s hero sheets (the schema the table host writes),
    /// in place of any battle running there, which is stopped. It is recorded and paced like any
    /// other, and its phones play it through [`super::play_router`].
    pub async fn start(
        &self,
        level: &str,
        party: Vec<serde_json::Value>,
    ) -> Result<(), BattleHostError> {
        self.start_with_states(level, party, Vec::new()).await
    }

    /// Starts `level`'s battle with `party` hero sheets and initial [`HeroBattleState`] resources
    /// applied before tick 1.
    pub async fn start_with_states(
        &self,
        level: &str,
        party: Vec<serde_json::Value>,
        hero_states: Vec<HeroBattleState>,
    ) -> Result<(), BattleHostError> {
        self.start_with_states_and_claims(level, party, hero_states, Vec::new())
            .await
            .map(|_| ())
    }

    /// Starts `level`'s battle with `party` hero sheets, initial [`HeroBattleState`] resources,
    /// and pre-claimed hero ids applied atomically before step 0. Returns how many spawned player
    /// heroes were pre-claimed.
    pub async fn start_with_states_and_claims(
        &self,
        level: &str,
        party: Vec<serde_json::Value>,
        hero_states: Vec<HeroBattleState>,
        claimed_heroes: Vec<String>,
    ) -> Result<usize, BattleHostError> {
        let init = LaunchInit {
            fresh_seed: true,
            hero_states,
            claimed_heroes,
            ..LaunchInit::default()
        };
        self.start_with_launch_init(level, self.active_preset(), party, init)
            .await
    }

    /// Extracts live [`BattleHeroStatesView`] for `level` from its running battle snapshot.
    pub async fn hero_states_view(
        &self,
        level: &str,
        allow_spawn: bool,
    ) -> Result<BattleHeroStatesView, BattleHostError> {
        let arena = self.arena_for_read(level, allow_spawn).await?;
        let snapshot = arena.snapshot().await.map_err(BattleHostError::Battle)?;
        let phase = snapshot
            .state
            .as_ref()
            .and_then(|s| s.get("phase"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("starting")
            .to_owned();
        let winner = snapshot
            .state
            .as_ref()
            .and_then(|s| s.get("winner"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let round = snapshot
            .turn
            .as_ref()
            .and_then(|t| t.get("round"))
            .and_then(serde_json::Value::as_u64)
            .and_then(|r| u32::try_from(r).ok())
            .unwrap_or(0);
        Ok(BattleHeroStatesView {
            level: level.to_owned(),
            phase,
            winner,
            round,
            hero_states: extract_hero_states(&snapshot),
        })
    }

    /// How `level`'s battle ended: `None` while it runs, or when none was started there.
    pub async fn outcome(&self, level: &str) -> Result<Option<BattleOutcome>, BattleHostError> {
        let Some(arena) = self.running(level).await else {
            return Ok(None);
        };
        let snapshot = arena.snapshot().await.map_err(BattleHostError::Battle)?;
        Ok(BattleOutcome::of(&snapshot))
    }

    /// `level`'s battle feed events numbered after `after_seq`, oldest first: only the newest the
    /// runtime keeps (the last 64; the replay file holds every one). Empty when no battle runs
    /// there.
    pub async fn events(
        &self,
        level: &str,
        after_seq: u64,
    ) -> Result<Vec<FeedEvent>, BattleHostError> {
        let Some(arena) = self.running(level).await else {
            return Ok(Vec::new());
        };
        let snapshot = arena.snapshot().await.map_err(BattleHostError::Battle)?;
        Ok(snapshot
            .feed
            .into_iter()
            .filter(|event| event.seq > after_seq)
            .collect())
    }

    /// Stops `level`'s battle (its recording stays on disk); whether one was running.
    pub async fn stop(&self, level: &str) -> bool {
        let stopped = self.arenas.lock().await.remove(level);
        self.standees.clear_level(level);
        self.custom_models.clear_level(level);
        let was_running = stopped.is_some();
        if let Some(arena) = stopped {
            retire(arena).await;
            self.notify_state_changed();
            let mut fields = serde_json::Map::new();
            fields.insert("level".to_owned(), serde_json::json!(level));
            self.log_structured(
                "arena",
                "info",
                "arena_stop",
                format!("battle stopped on {level}"),
                fields,
            );
        }
        was_running
    }

    /// `level`'s battle when one is running; none is started.
    pub(crate) async fn running(&self, level: &str) -> Option<Arc<Arena>> {
        self.arenas.lock().await.get(level).cloned()
    }

    /// Next gauntlet wave offered to the Phone Hand when the heroes have won the current wave.
    pub(crate) async fn next_wave_offer(
        &self,
        level: &str,
        view: &df_battle_hand::wire::HandView,
    ) -> Option<df_battle_hand::wire::NextWaveOffer> {
        if view.phase != df_battle_hand::wire::HandPhase::Ended
            || view.winner.as_deref() != Some("heroes")
        {
            return None;
        }
        let book = self.gauntlets.lock().await;
        let session = book.get(level)?;
        let next = session.waves.get(session.current_wave + 1)?;
        Some(df_battle_hand::wire::NextWaveOffer {
            wave_number: session.current_wave + 2,
            total_waves: session.waves.len(),
            wave_title: next.title.clone(),
            boss_name: next.boss_name.clone(),
        })
    }

    /// The hero sheets new battles start with.
    pub(super) fn party(&self) -> Vec<serde_json::Value> {
        self.party
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Reads the party's sheets again (a restart's), logging them when they changed; a sheet that
    /// cannot be read keeps the party as it was and is returned as the problem.
    pub(super) async fn reread_party(&self) -> Result<(), String> {
        let Some(path) = self.settings.party.clone() else {
            return Ok(());
        };
        let heroes = tokio::task::spawn_blocking(move || read_party(&path))
            .await
            .map_err(|_| "reading the party was interrupted".to_owned())?
            .map_err(|error| error.to_string())?;
        let mut party = self
            .party
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *party != heroes {
            log_party(&heroes);
            *party = heroes;
        }
        Ok(())
    }

    /// Restarts `level`'s battle: a new one when the party changed since it started, else the
    /// running one from its start.
    pub(super) async fn restart(&self, arena: &Arena) -> Result<(), String> {
        if arena.party() == self.party().as_slice()
            && arena.preset() == self.active_preset().as_deref()
        {
            return arena.reset().await.map_err(|error| error.to_string());
        }
        self.arenas.lock().await.remove(arena.level());
        match self.arena(arena.level()).await {
            Ok(_) => Ok(()),
            Err(BattleHostError::UnknownLevel) => Err("the level is gone".to_owned()),
            Err(BattleHostError::NotStarted) => Err("no active battle is running".to_owned()),
            Err(BattleHostError::Battle(error)) => Err(error.to_string()),
        }
    }

    /// `level`'s battle for a phone; under signed seats, only an already-started arena is returned
    /// (preventing non-host clients from lazily spawning arenas), while open dev seats keep lazy
    /// start. Returns `None` (logged) when the battle is not active or cannot be reached.
    pub(crate) async fn hand_arena(&self, level: &str) -> Option<Arc<Arena>> {
        let allow_spawn = self.seats().check_host(&HeaderMap::new()).await.is_ok();
        match self.arena_for_read(level, allow_spawn).await {
            Ok(arena) => Some(arena),
            Err(refusal) => {
                let reason = match refusal {
                    BattleHostError::UnknownLevel => "no_level".to_owned(),
                    BattleHostError::NotStarted => "not_started".to_owned(),
                    BattleHostError::Battle(error) => format!("{:?}", error.to_string()),
                };
                record(format!(
                    "BATTLE hand refused level={} request=arena error={reason}",
                    sanitize_log_token(level)
                ));
                None
            }
        }
    }

    /// Returns `level`'s running arena when `allow_spawn` is false (returning
    /// [`BattleHostError::NotStarted`] if the level exists but has not been started), or lazily
    /// starts it when `allow_spawn` is true (host-authorized or open dev seats).
    pub(crate) async fn arena_for_read(
        &self,
        level: &str,
        allow_spawn: bool,
    ) -> Result<Arc<Arena>, BattleHostError> {
        if allow_spawn {
            return self.arena(level).await;
        }
        if let Some(arena) = self.running(level).await {
            return Ok(arena);
        }
        if self.floors.contains_key(level) {
            Err(BattleHostError::NotStarted)
        } else {
            Err(BattleHostError::UnknownLevel)
        }
    }

    /// `level`'s battle, started now with the host's party when it is not running yet.
    pub(crate) async fn arena(&self, level: &str) -> Result<Arc<Arena>, BattleHostError> {
        let mut arenas = self.arenas.lock().await;
        if let Some(arena) = arenas.get(level) {
            return Ok(Arc::clone(arena));
        }
        let arena = self.launch(level, self.party()).await?;
        arenas.insert(level.to_owned(), Arc::clone(&arena));
        Ok(arena)
    }

    /// A new battle on `level` with `party`'s heroes, recorded and paced.
    async fn launch(
        &self,
        level: &str,
        party: Vec<serde_json::Value>,
    ) -> Result<Arc<Arena>, BattleHostError> {
        self.launch_with_preset_and_init(level, self.active_preset(), party, LaunchInit::default())
            .await
    }

    async fn launch_with_preset_and_init(
        &self,
        level: &str,
        preset: Option<String>,
        party: Vec<serde_json::Value>,
        init: LaunchInit,
    ) -> Result<Arc<Arena>, BattleHostError> {
        let floor = self
            .floors
            .get(level)
            .ok_or(BattleHostError::UnknownLevel)?;
        let grid: Arc<dyn BattleGrid> = Arc::clone(floor) as Arc<dyn BattleGrid>;
        let scene_id = self
            .scene(level)
            .await
            .0
            .map_or_else(|| level.to_owned(), |scene| scene.scene_id);
        let source = ReplaySource {
            level: level.to_owned(),
            scene: scene_id,
            // Only draw at launch. Seeks, reconnects and replay loads retain
            // the recorded value. Keep integers exact for JSON and Lua.
            seed: if init.fresh_seed {
                use std::hash::{BuildHasher, RandomState};
                RandomState::new().hash_one((level, self.settings.seed)) & ((1_u64 << 53) - 1)
            } else {
                self.settings.seed
            },
            preset,
            party,
            directory: self.settings.replays_directory.clone(),
        };
        let arena = Arena::start_notifying_with_init(
            self.config(&source, grid),
            source,
            self.settings.tick,
            Arc::clone(&self.state_version),
            Arc::clone(&self.log_sink),
            Arc::clone(&self.toggles),
            LaunchInit {
                custom_models: Some(Arc::clone(&self.custom_models)),
                ..init
            },
        )
        .await
        .map_err(BattleHostError::Battle)?;
        let mut fields = serde_json::Map::new();
        fields.insert("level".to_owned(), serde_json::json!(level));
        fields.insert("seed".to_owned(), serde_json::json!(arena.seed()));
        fields.insert("tick_ms".to_owned(), serde_json::json!(arena.tick_ms()));
        fields.insert("paused".to_owned(), serde_json::json!(arena.paused()));
        fields.insert(
            "claimed".to_owned(),
            serde_json::json!(arena.initial_claimed_count()),
        );
        self.log_structured(
            "arena",
            "info",
            "arena_start",
            format!("battle started on {level}"),
            fields,
        );
        Ok(arena)
    }

    /// The battle `source` describes, on `grid`.
    fn config(&self, source: &ReplaySource, grid: Arc<dyn BattleGrid>) -> BattleConfig {
        BattleConfig {
            assets_root: self.settings.assets_directory.clone(),
            seed: source.seed,
            grid,
            level_id: source.level.clone(),
            scene_id: source.scene.clone(),
            preset: source.preset.clone(),
            party: source.party.clone(),
        }
    }

    /// Replaces `level`'s battle with saved replay `id`, shown from its step 0 and paused. The
    /// battle it replaces was recorded as it went, so nothing of it is lost.
    pub(super) async fn load_replay(
        &self,
        level: &str,
        id: &str,
    ) -> Result<Arc<Arena>, BattleHostError> {
        let floor = self
            .floors
            .get(level)
            .ok_or(BattleHostError::UnknownLevel)?;
        let (directory, wanted) = (self.settings.replays_directory.clone(), id.to_owned());
        let recording = tokio::task::spawn_blocking(move || read_replay(&directory, &wanted))
            .await
            .map_err(|_| BattleHostError::Battle(ArenaError::Interrupted))?
            .map_err(|error| BattleHostError::Battle(ArenaError::Replay(error)))?;
        let header = &recording.header;
        if header.level != level {
            return Err(BattleHostError::Battle(ArenaError::Replay(
                ReplayError::OtherLevel {
                    id: header.id.clone(),
                    level: header.level.clone(),
                },
            )));
        }
        let source = ReplaySource {
            level: level.to_owned(),
            scene: header.scene.clone(),
            seed: header.seed,
            preset: header.preset.clone(),
            party: header.party.clone(),
            directory: self.settings.replays_directory.clone(),
        };
        let grid: Arc<dyn BattleGrid> = Arc::clone(floor) as Arc<dyn BattleGrid>;
        let mut arenas = self.arenas.lock().await;
        let arena = Arena::load_notifying(
            self.config(&source, grid),
            source,
            self.settings.tick,
            recording,
            Arc::clone(&self.state_version),
            Arc::clone(&self.log_sink),
            Arc::clone(&self.toggles),
        )
        .await
        .map_err(BattleHostError::Battle)?;
        arenas.insert(level.to_owned(), Arc::clone(&arena));
        drop(arenas);
        self.notify_state_changed();
        Ok(arena)
    }

    /// The scene manifest naming `level`, and the manifests that could not be read.
    pub(crate) async fn scene(&self, level: &str) -> (Option<SceneView>, Vec<String>) {
        let (assets, level) = (self.settings.assets_directory.clone(), level.to_owned());
        tokio::task::spawn_blocking(move || scene_for(&assets, &level))
            .await
            .unwrap_or_else(|_| {
                (
                    None,
                    vec!["the scene manifests could not be read".to_owned()],
                )
            })
    }

    /// The battles a dev action reaches: `level`'s (started if need be), or every running one.
    pub(super) async fn targets(
        &self,
        level: Option<&str>,
    ) -> Result<Vec<Arc<Arena>>, BattleHostError> {
        match level {
            Some(level) => Ok(vec![self.arena(level).await?]),
            None => Ok(self.arenas.lock().await.values().cloned().collect()),
        }
    }
}

/// Drops a battle that was taken out of the host on the blocking pool: the last handle joins its
/// runtime's owner thread, which may be finishing a tick.
async fn retire(arena: Arc<Arena>) {
    // A drop that panicked has nothing left to stop.
    let _ = tokio::task::spawn_blocking(move || drop(arena)).await;
}
