//! Tests of Tempo state atomic persistence and restart recovery (`ALPHA-142`).

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use super::request::{ImpulseRequest, Momentum, PhaseKey};
use super::routes::TempoDirector;
use super::state_store::{
    PersistedRecentImpulse, PersistedTempoState, TEMPO_STATE_FILE, TEMPO_STATE_VERSION,
    clear_in_dir, load_from_dir, save_to_dir, state_path,
};
use super::table::MusicTable;
use crate::music::MusicService;
use crate::narrative::{MusicMood, NarrativeSignal};
use crate::test_support::{STARTER_FILES, start};

const ADVENTURE_TABLE: &str = include_str!("../../../../assets/playground/adventure.music.json");

#[test]
fn save_and_reload_round_trips_state_and_ignores_missing_or_corrupt_files() {
    let dir = tempfile::tempdir().unwrap();

    assert_eq!(load_from_dir(dir.path()), Ok(None));

    let sample = PersistedTempoState {
        version: TEMPO_STATE_VERSION,
        profile: Some("action".to_owned()),
        mood: Some("combat_start".to_owned()),
        phase: PhaseKey::Peak,
        intensity: 840,
        inertia: 320,
        momentum: Momentum::Rising,
        target: 840,
        fatigue: 120,
        track_media: Some("adventure-action-deadbeef.mp3".to_owned()),
        volume_percent: Some(34),
        recent: vec![PersistedRecentImpulse {
            kind: "combat_start".to_owned(),
            intensity: 1_000,
            age_ms: 4_500,
            note: Some("narrative:mood_combat_start".to_owned()),
        }],
        saved_at_ms: 1_700_000_000_000,
    };

    save_to_dir(dir.path(), &sample).unwrap();
    assert_eq!(load_from_dir(dir.path()), Ok(Some(sample)));

    std::fs::write(dir.path().join(TEMPO_STATE_FILE), b"{not-valid-json").unwrap();
    assert_eq!(load_from_dir(dir.path()), Err("corrupt"));

    let bad_version = concat!(
        r#"{"version":99,"phase":"calm","intensity":100,"inertia":0,"#,
        r#""momentum":"stable","target":100,"fatigue":0,"saved_at_ms":1}"#
    );
    std::fs::write(dir.path().join(TEMPO_STATE_FILE), bad_version).unwrap();
    assert_eq!(load_from_dir(dir.path()), Err("unsupported_version"));

    clear_in_dir(dir.path());
    assert_eq!(load_from_dir(dir.path()), Ok(None));
}

#[tokio::test]
async fn tempo_director_persists_high_tension_and_restores_profile_and_tv_track_after_restart() {
    let running = start(&STARTER_FILES).await;
    running.switch_music_on();
    running.write_asset(
        "fixtures/one.json",
        concat!(
            r#"{"name":"One","tv":{"place":"Here","status":{"kind":"ok"},"elements":[]},"#,
            r#""phone":{"hero":"Pip","status":{"kind":"ok"}}}"#
        ),
    );
    crate::playground::go_fixture(&running.state, "one.json")
        .await
        .unwrap();

    // Use a zero-dwell copy of adventure.music.json so the combat switch fires immediately.
    let mut table_json: Value = serde_json::from_str(ADVENTURE_TABLE).unwrap();
    table_json["director"]["min_dwell_ms"] = 0.into();
    table_json["director"]["tick_ms"] = 250.into();
    let table_bytes = serde_json::to_vec(&table_json).unwrap();
    let table = MusicTable::from_json(&table_bytes).unwrap();
    for profile in &table.profiles {
        let track = profile.track_name(&table.director);
        running.write_asset(&format!("media/{track}.mp3"), "ID3 fake mp3");
    }

    // Boot 1: drive Tempo into high-tension combat state and wait for the conductor to cue it.
    let director_before =
        TempoDirector::new(Arc::clone(&running.state), MusicService::from_environment());
    director_before.load_table(&table_bytes).unwrap();
    let _ = director_before.reset().await.unwrap();
    let pushed = director_before
        .signal(NarrativeSignal::Mood(MusicMood::CombatStart))
        .await
        .unwrap();
    assert!(
        pushed.intensity >= 660,
        "combat_start should push intensity high, got {}",
        pushed.intensity
    );

    let action_track = table
        .profiles
        .iter()
        .find(|profile| profile.id == "action")
        .unwrap()
        .track_name(&table.director);
    let expected_media = format!("{action_track}.mp3");
    for _ in 0..40 {
        let on_disk = load_from_dir(running.state.players_dir()).ok().flatten();
        if on_disk
            .as_ref()
            .and_then(|state| state.track_media.as_deref())
            == Some(expected_media.as_str())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let persisted = load_from_dir(running.state.players_dir())
        .unwrap()
        .expect("tempo-state.json should be written on signal/switch");
    assert_eq!(persisted.profile.as_deref(), Some("action"));
    assert_eq!(persisted.mood.as_deref(), Some("combat_start"));
    assert!(persisted.intensity >= 660);
    assert_eq!(
        persisted.track_media.as_deref(),
        Some(expected_media.as_str())
    );
    assert_eq!(persisted.volume_percent, Some(34));

    // Simulate container restart: drop the prior director and build a fresh AppState +
    // TempoDirector sharing only the persisted `<players_dir>/tempo-state.json` and media files.
    drop(director_before);
    let restarted_log = Arc::new(crate::event_log::EventLog::default());
    let restarted_state = Arc::new(crate::state::AppState::new(
        df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
        crate::observe::HostEventSink::new(restarted_log, Arc::new(crate::observe::WallClock)),
        None,
        running.state.playground().files().assets().to_path_buf(),
        running.state.playground().files().clone(),
    ));
    let _ = restarted_state.playground().change_all(
        vec![df_playground::controls::ControlsChange::Music(true)],
        &[],
        0,
        |_| {},
    );
    crate::playground::go_fixture(&restarted_state, "one.json")
        .await
        .unwrap();
    assert!(
        restarted_state
            .playground()
            .snapshot()
            .scene
            .music
            .set_value()
            .is_none()
    );

    let director_after = TempoDirector::new(
        Arc::clone(&restarted_state),
        MusicService::from_environment(),
    );
    director_after.load_table(&table_bytes).unwrap();
    let restored = director_after.restore_persisted().await.unwrap();
    assert!(restored, "persisted tempo state should restore on boot");

    let view = director_after.state().unwrap();
    assert!(
        view.intensity >= 660,
        "restored intensity should preserve high tension, got {}",
        view.intensity
    );
    assert_eq!(
        view.playing
            .as_ref()
            .map(|playing| playing.profile.as_str()),
        Some("action")
    );
    assert!(
        view.recent
            .iter()
            .any(|recent| recent.kind == "combat_start"),
        "restored recent impulses should keep combat_start in window: {:?}",
        view.recent
    );
    let music = restarted_state
        .playground()
        .snapshot()
        .scene
        .music
        .set_value()
        .cloned()
        .expect("restored track should be immediately applied onto the TV scene");
    assert_eq!(music.media, expected_media);
    assert_eq!(music.volume_percent, 34);

    // Corrupt tempo-state.json on a subsequent boot is gracefully ignored without error.
    std::fs::write(state_path(restarted_state.players_dir()), b"corrupt!!!").unwrap();
    let director_corrupt = TempoDirector::new(
        Arc::clone(&restarted_state),
        MusicService::from_environment(),
    );
    director_corrupt.load_table(&table_bytes).unwrap();
    assert!(!director_corrupt.restore_persisted().await.unwrap());

    // Subsequent signal still persists cleanly over a fresh file.
    let _ = director_after
        .impulse(ImpulseRequest {
            kind: "danger".to_owned(),
            intensity: Some(800),
            note: None,
        })
        .await
        .unwrap();
    assert!(
        restarted_state
            .players_dir()
            .join(TEMPO_STATE_FILE)
            .is_file()
    );
}
