//! The production host never takes the development settings file: a switch saved while
//! developing (a mute, a voice switch) does not reach a customer's phone.

use tempfile::TempDir;

use df_playground::controls::Controls;

use super::{SETTINGS_FILE, is_remembered_change};
use crate::playground::{PlaygroundFiles, PlaygroundState};

#[test]
fn a_saved_development_mute_and_voice_switch_do_not_reach_a_production_run() {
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
