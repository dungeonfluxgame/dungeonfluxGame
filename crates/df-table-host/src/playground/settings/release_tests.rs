//! The production host never takes the development settings file: a switch saved while
//! developing (a mute, a voice switch) does not reach a customer's phone.

use tempfile::TempDir;

use df_playground::controls::Controls;

use super::{SETTINGS_FILE, is_remembered_change};
use crate::playground::{PlaygroundFiles, PlaygroundState};

#[test]
fn a_saved_development_mute_and_voice_switch_do_not_reach_a_production_run() {
    let _turn = crate::credentials::TEST_CREDENTIALS_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let assets = TempDir::new().expect("makes a directory");
    let saved = concat!(
        r#"{"tts_on":true,"stt_on":true,"#,
        r#""audio":{"sound_on":false,"music_on":true,"volume_percent":3}}"#
    );
    std::fs::write(assets.path().join(SETTINGS_FILE), saved).expect("writes the saved switches");
    let state = PlaygroundState::new(
        PlaygroundFiles::new(assets.path().to_path_buf(), "pkg".into()),
        "boot".to_owned(),
    );
    assert_eq!(state.snapshot().controls, Controls::default());
    let line = state.restore_line();
    assert!(
        line.starts_with("PLAYGROUND settings_restored source=release_defaults"),
        "{line}"
    );
}

#[test]
fn a_production_run_remembers_no_switch() {
    let before = Controls::default();
    let mut after = before.clone();
    after.tts_on = !after.tts_on;
    after.audio.sound_on = !after.audio.sound_on;
    assert!(!is_remembered_change(&before, &after));
}

#[test]
fn release_defaults_enable_audio_tts_stt_and_music_when_elevenlabs_credentials_installed() {
    let _turn = crate::credentials::TEST_CREDENTIALS_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let grant: df_campaign::table_link::descriptor::ProviderGrant =
        serde_json::from_value(serde_json::json!({
            "selection": [
                {"capability": "voice", "provider": "elevenlabs", "model": "eleven_flash_v2_5"},
                {"capability": "speech", "provider": "elevenlabs", "model": "scribe_v2"},
                {"capability": "music", "provider": "elevenlabs", "model": "music_v1"},
            ],
            "keys": [
                {"provider": "elevenlabs", "key": "el-test-key"},
            ],
        }))
        .expect("provider grant");
    let _held =
        crate::credentials::install(crate::credentials::HostCredentials::from_grant(&grant));
    let assets = TempDir::new().expect("makes a directory");
    let state = PlaygroundState::new(
        PlaygroundFiles::new(assets.path().to_path_buf(), "pkg".into()),
        "boot".to_owned(),
    );
    let controls = state.snapshot().controls;
    assert!(controls.audio.sound_on);
    assert!(controls.audio.music_on);
    assert!(controls.tts_on);
    assert!(controls.stt_on);
    let line = state.restore_line();
    assert!(
        line.contains("source=release_defaults")
            && line.contains("tts=true")
            && line.contains("stt=true")
            && line.contains("sound=true")
            && line.contains("music=true"),
        "{line}"
    );
}
