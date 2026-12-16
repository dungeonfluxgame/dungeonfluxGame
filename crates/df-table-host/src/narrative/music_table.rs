//! Adventure soundtrack music table loading, background track preparation, and typed musical
//! impulses emitted from the Narrative Engine into [`crate::tempo::TempoDirector`] (`ALPHA-037`,
//! `ALPHA-052`, `ALPHA-142`).

use std::path::Path;
use std::sync::Arc;

use df_campaign::table_link::descriptor::ProviderCapability;
use df_playground::controls::ControlsChange;
use serde::Deserialize;

use super::scene_plate;
use crate::state::AppState;
use crate::tempo::request::ImpulseRequest;
use crate::tempo::{TempoDirector, TempoSignal};

/// Adventure soundtrack music table filename in the playground assets directory (`ALPHA-037`).
pub const ADVENTURE_MUSIC_TABLE_FILE: &str = "adventure.music.json";
/// Optional environment variable overriding the adventure music table file path at runtime.
pub const ADVENTURE_MUSIC_TABLE_ENV: &str = "DF_ADVENTURE_MUSIC_TABLE";
/// Optional environment variable toggling background `adventure.music.json` track preparation
/// (default `true`; `"false"` or `"0"` skips auto-prepare in offline/headless runs; `ALPHA-052`).
pub const ADVENTURE_MUSIC_PREPARE_ENV: &str = "DF_ADVENTURE_MUSIC_PREPARE";
/// Container fallback path for the adventure music table when `/var/lib/.../playground` lacks one.
const DOCKER_ADVENTURE_MUSIC_TABLE_PATH: &str =
    "/opt/dungeonflux/assets/playground/adventure.music.json";
/// Embedded default adventure music table compiled into the binary as a last-resort fallback.
const EMBEDDED_ADVENTURE_MUSIC_TABLE: &str =
    include_str!("../../../../assets/playground/adventure.music.json");

/// Closed musical mood vocabulary returned by the Storyteller on each gameplay turn (`ALPHA-037`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MusicMood {
    Calm,
    Exploration,
    Mystery,
    Tension,
    Danger,
    CombatStart,
    Victory,
}

impl MusicMood {
    pub const ALL: [Self; 7] = [
        Self::Calm,
        Self::Exploration,
        Self::Mystery,
        Self::Tension,
        Self::Danger,
        Self::CombatStart,
        Self::Victory,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Calm => "calm",
            Self::Exploration => "exploration",
            Self::Mystery => "mystery",
            Self::Tension => "tension",
            Self::Danger => "danger",
            Self::CombatStart => "combat_start",
            Self::Victory => "victory",
        }
    }
}

/// Typed musical impulses emitted by the narrative engine into [`crate::tempo::TempoDirector`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NarrativeSignal {
    OpeningScene,
    SceneAdvance,
    Mood(MusicMood),
}

impl NarrativeSignal {
    pub const fn kind(self) -> &'static str {
        match self {
            Self::OpeningScene | Self::SceneAdvance => "scene_change",
            Self::Mood(mood) => mood.key(),
        }
    }
}

impl TempoSignal for NarrativeSignal {
    fn into_impulse(self) -> ImpulseRequest {
        let note = match self {
            Self::OpeningScene => "narrative:opening_scene",
            Self::SceneAdvance => "narrative:scene_advance",
            Self::Mood(MusicMood::Calm) => "narrative:mood_calm",
            Self::Mood(MusicMood::Exploration) => "narrative:mood_exploration",
            Self::Mood(MusicMood::Mystery) => "narrative:mood_mystery",
            Self::Mood(MusicMood::Tension) => "narrative:mood_tension",
            Self::Mood(MusicMood::Danger) => "narrative:mood_danger",
            Self::Mood(MusicMood::CombatStart) => "narrative:mood_combat_start",
            Self::Mood(MusicMood::Victory) => "narrative:mood_victory",
        };
        ImpulseRequest {
            kind: self.kind().to_owned(),
            intensity: None,
            note: Some(note.to_owned()),
        }
    }
}

/// Parses `DF_ADVENTURE_MUSIC_PREPARE` (default `true`; `"false"` or `"0"` disables auto-prepare).
pub(crate) fn parse_adventure_music_prepare(raw: Option<&str>) -> bool {
    scene_plate::parse_bool_env(raw, true)
}

fn adventure_music_prepare_enabled() -> bool {
    parse_adventure_music_prepare(crate::environment::text(ADVENTURE_MUSIC_PREPARE_ENV).as_deref())
}

/// Loads `adventure.music.json` into `tempo` (trying `DF_ADVENTURE_MUSIC_TABLE` first when set,
/// then the playground assets dir, then the Docker `/opt/dungeonflux/assets/playground` path, then
/// the embedded repo default), resets the tempo run to play its base profile, enables TV music
/// playback when creation is not paused, and spawns bounded background track preparation when
/// `DF_ADVENTURE_MUSIC_PREPARE` is enabled and music is configured or cached (`ALPHA-052`).
pub(crate) async fn load_adventure_music_table(app: &Arc<AppState>, tempo: &Arc<TempoDirector>) {
    let _ = load_adventure_music_table_with_restore(app, tempo, false).await;
}

/// Loads `adventure.music.json` into `tempo` and, when `restore_persisted` is `true`, attempts to
/// reload `<players_dir>/tempo-state.json` first (`ALPHA-142`). Returns `true` if persisted tempo
/// state was restored (so callers preserve the restored tension/profile instead of resetting to
/// `OpeningScene`).
pub(super) async fn load_adventure_music_table_with_restore(
    app: &Arc<AppState>,
    tempo: &Arc<TempoDirector>,
    restore_persisted: bool,
) -> bool {
    let assets_path = app
        .playground()
        .files()
        .assets()
        .join(ADVENTURE_MUSIC_TABLE_FILE);
    let docker_path = Path::new(DOCKER_ADVENTURE_MUSIC_TABLE_PATH);
    let env_override = crate::environment::path(ADVENTURE_MUSIC_TABLE_ENV);
    let (source, bytes): (&'static str, Vec<u8>) = if let Some(ref override_path) = env_override {
        match tokio::fs::read(override_path).await {
            Ok(bytes) => ("env", bytes),
            Err(error) => {
                app.record_line_and_echo(format!(
                    "NARRATIVE tempo_warning action=read_env_table env={ADVENTURE_MUSIC_TABLE_ENV} \
                     error={}",
                    error.kind()
                ));
                read_default_adventure_table(&assets_path, docker_path).await
            }
        }
    } else {
        read_default_adventure_table(&assets_path, docker_path).await
    };
    if let Err(error) = tempo.load_table(&bytes) {
        app.record_line_and_echo(format!(
            "NARRATIVE tempo_warning action=load_table source={source} error={}",
            error.key()
        ));
        return false;
    }
    let restored = if restore_persisted {
        match tempo.restore_persisted().await {
            Ok(restored) => restored,
            Err(error) => {
                app.record_line_and_echo(format!(
                    "NARRATIVE tempo_warning action=restore source={source} error={}",
                    error.key()
                ));
                false
            }
        }
    } else {
        false
    };
    if !restored && let Err(error) = tempo.reset().await {
        app.record_line_and_echo(format!(
            "NARRATIVE tempo_warning action=reset source={source} error={}",
            error.key()
        ));
        return false;
    }
    if !tempo.creation_paused() {
        let _ = app
            .playground()
            .change_all(vec![ControlsChange::Music(true)], &[], 0, |_| {});
    }
    app.record_line(format!(
        "NARRATIVE tempo_loaded table={ADVENTURE_MUSIC_TABLE_FILE} source={source} \
         restored={restored}"
    ));
    maybe_spawn_adventure_music_prepare(app, tempo, bytes, restored);
    restored
}

fn maybe_spawn_adventure_music_prepare(
    app: &Arc<AppState>,
    tempo: &Arc<TempoDirector>,
    table_bytes: Vec<u8>,
    restored: bool,
) {
    if !adventure_music_prepare_enabled() {
        app.record_line("NARRATIVE tempo_prepare_skipped reason=disabled".to_owned());
        return;
    }
    let music_configured = crate::credentials::key(ProviderCapability::Music).is_some();
    let has_cached_tracks = crate::tempo::table::MusicTable::from_json(&table_bytes)
        .ok()
        .is_some_and(|table| {
            table.profiles.iter().any(|profile| {
                crate::music::cache::has_cached(app, &profile.prompt, profile.length_seconds)
            })
        });
    if !music_configured && !has_cached_tracks {
        app.record_line("NARRATIVE tempo_prepare_skipped reason=not_configured".to_owned());
        return;
    }
    let mut guard = app.narrative().lock();
    if guard
        .music_prepare_task
        .as_ref()
        .is_some_and(|handle| !handle.is_finished())
    {
        app.record_line("NARRATIVE tempo_prepare_skipped reason=in_flight".to_owned());
        return;
    }
    let task_app = Arc::clone(app);
    let task_tempo = Arc::clone(tempo);
    let handle = tokio::spawn(async move {
        prepare_adventure_tracks(&task_app, &task_tempo, &table_bytes, restored).await;
    });
    guard.music_prepare_task = Some(handle);
}

#[cfg(feature = "dev-surfaces")]
async fn prepare_adventure_tracks(
    app: &Arc<AppState>,
    tempo: &Arc<TempoDirector>,
    _table_bytes: &[u8],
    restored: bool,
) {
    let paused = tempo.creation_paused();
    match tempo.prepare().await {
        Ok(report) => {
            let reason = if report.failed == 0 {
                "none"
            } else if paused {
                "paused"
            } else {
                "compose_failed"
            };
            app.record_line_and_echo(format!(
                "NARRATIVE tempo_prepared composed={} reused={} failed={} paused={paused} \
                 reason={reason}",
                report.composed, report.reused, report.failed
            ));
            if report.composed + report.reused > 0 {
                let _ =
                    app.playground()
                        .change_all(vec![ControlsChange::Music(true)], &[], 0, |_| {});
                if let Err(error) = tempo.tick().await {
                    app.record_line(format!(
                        "NARRATIVE tempo_warning action=tick error={}",
                        error.key()
                    ));
                }
                if !restored {
                    emit_tempo_signal(app, NarrativeSignal::OpeningScene).await;
                }
            }
        }
        Err(error) => {
            app.record_line_and_echo(format!(
                "NARRATIVE tempo_warning action=prepare paused={paused} error={}",
                error.key()
            ));
        }
    }
}

#[cfg(not(feature = "dev-surfaces"))]
async fn prepare_adventure_tracks(
    app: &Arc<AppState>,
    tempo: &Arc<TempoDirector>,
    table_bytes: &[u8],
    restored: bool,
) {
    let Ok(table) = crate::tempo::table::MusicTable::from_json(table_bytes) else {
        app.record_line_and_echo(
            "NARRATIVE tempo_warning action=prepare error=no_table".to_owned(),
        );
        return;
    };
    let music = crate::music::MusicService::from_environment();
    let paused = tempo.creation_paused();
    let ready = if paused {
        let names: Vec<String> = table
            .profiles
            .iter()
            .map(|profile| profile.track_name(&table.director))
            .collect();
        crate::music::routes::held_files(app, &names)
            .await
            .unwrap_or_else(|_| vec![None; names.len()])
    } else {
        Vec::new()
    };
    let mut composed = 0_usize;
    let mut reused = 0_usize;
    let mut failed = 0_usize;
    let mut first_reason: Option<&'static str> = None;
    for (index, profile) in table.profiles.iter().enumerate() {
        let request = profile.music_request(&table.director);
        if paused
            && ready.get(index).and_then(Option::as_ref).is_none()
            && !crate::music::cache::has_cached(app, &profile.prompt, profile.length_seconds)
        {
            first_reason.get_or_insert("paused");
            failed += 1;
            continue;
        }
        match music.ensure(app, &request).await {
            Ok(ensured) => match (ensured.source, ensured.compose_ms) {
                (crate::music::MusicSource::Composed, Some(_)) => composed += 1,
                _ => reused += 1,
            },
            Err(error) => {
                first_reason.get_or_insert(error.key());
                failed += 1;
            }
        }
    }
    let reason = first_reason.unwrap_or("none");
    app.record_line_and_echo(format!(
        "NARRATIVE tempo_prepared composed={composed} reused={reused} failed={failed} \
         paused={paused} reason={reason}"
    ));
    if composed + reused > 0 {
        let _ = app
            .playground()
            .change_all(vec![ControlsChange::Music(true)], &[], 0, |_| {});
        if !restored {
            emit_tempo_signal(app, NarrativeSignal::OpeningScene).await;
        }
    }
}

async fn read_default_adventure_table(
    assets_path: &Path,
    docker_path: &Path,
) -> (&'static str, Vec<u8>) {
    match tokio::fs::read(assets_path).await {
        Ok(bytes) => ("assets", bytes),
        Err(_) => match tokio::fs::read(docker_path).await {
            Ok(bytes) => ("opt", bytes),
            Err(_) => (
                "embedded",
                EMBEDDED_ADVENTURE_MUSIC_TABLE.as_bytes().to_vec(),
            ),
        },
    }
}

/// Emits a typed [`NarrativeSignal`] to `app.tempo()`, logging a warning if the signal fails
/// instead of discarding the error silently (`ALPHA-037`).
pub(crate) async fn emit_tempo_signal(app: &AppState, signal: NarrativeSignal) {
    let Some(tempo) = app.tempo() else {
        return;
    };
    if let Err(error) = tempo.signal(signal).await {
        app.record_line_and_echo(format!(
            "NARRATIVE tempo_warning action=signal kind={} error={}",
            signal.kind(),
            error.key()
        ));
    }
}
