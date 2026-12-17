//! The switches the host remembers from one run to the next: the overlays, the voice switches and
//! the sound, kept in `settings.json` beside the playground's other files.
//!
//! A change of one of them is saved whole or not at all (`atomic_file`), so a stop in the middle
//! of one never leaves half a file. A run reads the file once, as it starts. No file, or one that
//! does not read, leaves every switch at its default, and every default that can spend money or
//! open a microphone is off (owner, 2026-11-10: a restart must never turn a paid switch back on).
//! An unreadable file is named in one audit line and never changes a switch by guessing.
//!
//! The file is a development host's: the production host (no `dev-surfaces`) neither reads nor
//! writes it, so a switch saved while developing (a mute, a voice switch) never reaches a
//! customer's phone. It starts every run at the release defaults (`Restore::Release`).

#[cfg(feature = "dev-surfaces")]
use std::fmt;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use df_playground::controls::{Controls, FrameLimit, StageResolution};
use df_playground::sound_plan::AudioPrefs;

use super::audit::playground_line;
use super::files::FileError;
use crate::blocking::{WriteLock, run_blocking};
#[cfg(feature = "dev-surfaces")]
use crate::io_cause::IoCause;
use crate::state::AppState;

const SETTINGS_FILE: &str = "settings.json";

/// Held while the file is written, so two changes at once leave the newer one's switches.
static SETTINGS_WRITE: WriteLock = WriteLock::new();

/// The controls that outlive a run of the host. A key the file lacks stays at its default.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct StoredSettings {
    show_unavailable: bool,
    show_grid: bool,
    show_sam: bool,
    tts_on: bool,
    stt_on: bool,
    audio: AudioPrefs,
    maintain_aspect_16_9: bool,
    stage_resolution: StageResolution,
    frame_limit: FrameLimit,
}

impl StoredSettings {
    pub(super) fn of(controls: &Controls) -> Self {
        Self {
            show_unavailable: controls.show_unavailable,
            show_grid: controls.show_grid,
            show_sam: controls.show_sam,
            tts_on: controls.tts_on,
            stt_on: controls.stt_on,
            audio: controls.audio,
            maintain_aspect_16_9: controls.maintain_aspect_16_9,
            stage_resolution: controls.stage_resolution,
            frame_limit: controls.frame_limit,
        }
    }

    /// `controls` with these switches in place of its own.
    pub(super) fn applied_to(&self, controls: Controls) -> Controls {
        Controls {
            show_unavailable: self.show_unavailable,
            show_grid: self.show_grid,
            show_sam: self.show_sam,
            tts_on: self.tts_on,
            stt_on: self.stt_on,
            audio: self.audio,
            maintain_aspect_16_9: self.maintain_aspect_16_9,
            stage_resolution: self.stage_resolution,
            frame_limit: self.frame_limit,
            ..controls
        }
    }

    /// Release defaults for a production host: sound is always on; TTS, STT, and Music default
    /// ON whenever their provider credentials are configured, and remain off cleanly when no
    /// speech/music credentials are installed (such as headless CI tests).
    #[cfg(any(test, not(feature = "dev-surfaces")))]
    pub(super) fn release_defaults_for(
        voice_configured: bool,
        stt_configured: bool,
        music_configured: bool,
    ) -> Self {
        let audio = AudioPrefs {
            sound_on: true,
            music_on: music_configured,
            ..AudioPrefs::default()
        };
        Self {
            tts_on: voice_configured,
            stt_on: stt_configured,
            audio,
            ..Self::default()
        }
    }

    /// Release defaults resolved from the host's installed provider credentials (or standalone
    /// environment credentials when `DF_TABLE_ENV_CREDENTIALS=true`).
    #[cfg(not(feature = "dev-surfaces"))]
    pub(super) fn release_defaults() -> Self {
        use df_campaign::table_link::descriptor::ProviderCapability;

        let env_speech_key = crate::credentials::env_credentials_enabled()
            && crate::environment::first_text(&crate::speech::limits::KEY_VARIABLES).is_some();
        let voice = crate::credentials::key(ProviderCapability::Voice).is_some() || env_speech_key;
        let stt = crate::credentials::key(ProviderCapability::Speech).is_some() || env_speech_key;
        let music = crate::credentials::key(ProviderCapability::Music).is_some() || env_speech_key;
        Self::release_defaults_for(voice, stt, music)
    }

    /// The switches as the audit line of a start or a save names them.
    fn pairs(&self) -> Vec<(&'static str, String)> {
        vec![
            ("unavailable", self.show_unavailable.to_string()),
            ("grid", self.show_grid.to_string()),
            ("sam", self.show_sam.to_string()),
            ("tts", self.tts_on.to_string()),
            ("stt", self.stt_on.to_string()),
            ("sound", self.audio.sound_on.to_string()),
            ("music", self.audio.music_on.to_string()),
            ("volume", self.audio.volume_percent.to_string()),
            ("aspect_16_9", self.maintain_aspect_16_9.to_string()),
            ("resolution", self.stage_resolution.key().to_owned()),
            ("frame_limit", self.frame_limit.key().to_owned()),
        ]
    }
}

/// Why the saved switches were not taken.
#[cfg(feature = "dev-surfaces")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsError {
    /// The file exists and could not be read.
    Unreadable { cause: IoCause },
    /// The file is not the switches' JSON.
    Malformed,
}

#[cfg(feature = "dev-surfaces")]
impl SettingsError {
    /// A closed word for the audit line.
    fn key(self) -> &'static str {
        match self {
            Self::Unreadable { .. } => "unreadable",
            Self::Malformed => "malformed",
        }
    }
}

#[cfg(feature = "dev-surfaces")]
impl fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { cause } => {
                write!(formatter, "the saved settings could not be read: {cause}")
            }
            Self::Malformed => formatter.write_str("the saved settings are not readable JSON"),
        }
    }
}

#[cfg(feature = "dev-surfaces")]
impl std::error::Error for SettingsError {}

/// How the switches of this run came to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Restore {
    /// There was no file: the defaults.
    #[cfg(feature = "dev-surfaces")]
    Defaults,
    /// The file was read.
    #[cfg(feature = "dev-surfaces")]
    Saved(StoredSettings),
    /// The file was there and could not be taken: the defaults.
    #[cfg(feature = "dev-surfaces")]
    Unusable(SettingsError),
    /// A production host, which never reads the development file: the defaults.
    #[cfg(not(feature = "dev-surfaces"))]
    Release,
}

impl Restore {
    /// The switches this run starts with.
    pub(super) fn settings(&self) -> StoredSettings {
        match self {
            #[cfg(feature = "dev-surfaces")]
            Self::Saved(settings) => settings.clone(),
            #[cfg(feature = "dev-surfaces")]
            Self::Defaults | Self::Unusable(_) => StoredSettings::default(),
            #[cfg(not(feature = "dev-surfaces"))]
            Self::Release => StoredSettings::release_defaults(),
        }
    }

    /// The audit line of the start: where the switches came from and what they are.
    pub(crate) fn line(&self) -> String {
        let mut pairs = vec![(
            "source",
            match self {
                #[cfg(feature = "dev-surfaces")]
                Self::Defaults => "defaults",
                #[cfg(feature = "dev-surfaces")]
                Self::Saved(_) => "file",
                #[cfg(feature = "dev-surfaces")]
                Self::Unusable(_) => "defaults_after_error",
                #[cfg(not(feature = "dev-surfaces"))]
                Self::Release => "release_defaults",
            }
            .to_owned(),
        )];
        #[cfg(feature = "dev-surfaces")]
        if let Self::Unusable(error) = self {
            pairs.push(("error", error.key().to_owned()));
        }
        pairs.extend(self.settings().pairs());
        playground_line("settings_restored", &pairs)
    }
}

/// Reads the saved switches in `directory`. A start-up read, before the host listens. The
/// production host reads nothing: its switches are the release defaults.
#[cfg(not(feature = "dev-surfaces"))]
pub(super) fn restore(_directory: &Path) -> Restore {
    Restore::Release
}

/// Reads the saved switches in `directory`. A start-up read, before the host listens.
#[cfg(feature = "dev-surfaces")]
pub(super) fn restore(directory: &Path) -> Restore {
    let bytes = match std::fs::read(directory.join(SETTINGS_FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Restore::Defaults,
        Err(error) => {
            return Restore::Unusable(SettingsError::Unreadable {
                cause: IoCause::from_kind(error.kind()),
            });
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(settings) => Restore::Saved(settings),
        Err(_) => Restore::Unusable(SettingsError::Malformed),
    }
}

fn write(directory: &Path, settings: &StoredSettings) -> Result<(), FileError> {
    let text =
        serde_json::to_vec_pretty(settings).map_err(|_| FileError::Io(ErrorKind::InvalidData))?;
    crate::atomic_file::write_atomically(directory, SETTINGS_FILE, &text).map_err(FileError::from)
}

/// Whether the change from `before` to `after` altered a switch the host remembers. The
/// production host remembers none, so it never writes the development file.
pub(super) fn is_remembered_change(before: &Controls, after: &Controls) -> bool {
    cfg!(feature = "dev-surfaces") && StoredSettings::of(before) != StoredSettings::of(after)
}

/// Saves the switches as they stand now, on the blocking pool, and writes the audit line of it:
/// `PLAYGROUND settings_saved ..` or `PLAYGROUND settings_unsaved error=<key>`. The switches are
/// read inside the write turn, so of two changes at once the file ends with the newer.
pub(super) async fn save(state: &Arc<AppState>) -> Result<(), FileError> {
    let worker = Arc::clone(state);
    let saved = run_blocking(
        move || {
            let _turn = SETTINGS_WRITE.lock();
            let settings = StoredSettings::of(&worker.playground().snapshot().controls);
            write(worker.playground().files().assets(), &settings).map(|()| settings)
        },
        FileError::Stopped,
    )
    .await;
    match &saved {
        Ok(settings) => state.record_line(playground_line("settings_saved", &settings.pairs())),
        Err(error) => state.record_line(playground_line(
            "settings_unsaved",
            &[("error", error.key().to_owned())],
        )),
    }
    saved.map(|_| ())
}

#[cfg(all(test, feature = "dev-surfaces"))]
mod settings_tests;

#[cfg(all(test, not(feature = "dev-surfaces")))]
mod release_tests;

#[cfg(test)]
mod release_default_tests {
    use df_playground::controls::Controls;

    use super::StoredSettings;

    #[test]
    fn release_defaults_enable_tts_stt_and_music_when_provider_keys_are_configured() {
        let configured = StoredSettings::release_defaults_for(true, true, true);
        let controls = configured.applied_to(Controls::default());
        assert!(controls.audio.sound_on);
        assert!(controls.audio.music_on);
        assert!(controls.tts_on);
        assert!(controls.stt_on);

        let unconfigured = StoredSettings::release_defaults_for(false, false, false);
        assert_eq!(
            unconfigured.applied_to(Controls::default()),
            Controls::default()
        );
    }
}
