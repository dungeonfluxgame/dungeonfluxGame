//! The voices file: which supplier voice speaks for which character.
//!
//! `voices.json` in the playground's assets folder holds `{"default": "<voice id>", "voices":
//! {"<character>": "<voice id>"}}`. A missing file is "no voices", never an error; a file that
//! does not read is a typed error. A voice id is an opaque reference to the supplier's voice: not
//! a permission and not an identity, and it is never written to an audit line. A voice is fixed
//! to a character by editing this file (`speech voice`, or a cast: `speech cast` and the first
//! line of a character who has none), written whole or not at all.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use df_content::persona::PersonaId;

use super::limits::{MAXIMUM_VOICE_ID_BYTES, MAXIMUM_VOICES, MAXIMUM_VOICES_FILE_BYTES};
use super::request::{SpeechError, VoiceCause, VoiceChanged, VoiceRow, VoicesCause};
use crate::atomic_file::write_atomically;
use crate::blocking::WriteLock;
use crate::dev_http::BodyError;
use crate::io_cause::IoCause;
use crate::state::AppState;

/// The voices file's name.
pub const VOICES_FILE: &str = "voices.json";

/// Held around every write of the voices file, so two edits never overwrite one another.
pub(super) static VOICE_WRITES: WriteLock = WriteLock::new();

/// Whose voice a line was spoken in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VoiceSource {
    /// A voice id the caller named.
    Override,
    /// The character's own voice.
    Character,
    /// The default voice.
    Default,
}

impl VoiceSource {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Override => "override",
            Self::Character => "character",
            Self::Default => "default",
        }
    }
}

/// The voice a line is spoken in and where it came from.
pub(super) struct ResolvedVoice {
    pub(super) id: String,
    pub(super) source: VoiceSource,
}

impl ResolvedVoice {
    /// The label of the profile that spoke: the model and where the voice came from, never the
    /// voice id.
    pub(super) fn profile(&self, model: &str) -> String {
        format!("{model}/{}", self.source.key())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoicesFile {
    #[serde(default)]
    default: Option<String>,
    #[serde(default)]
    voices: BTreeMap<String, String>,
}

/// The voices file as it was read.
pub(super) struct VoiceBook {
    file: VoicesFile,
}

/// The voices file of the host's playground, isolated per session when `app.session_id()` is set.
pub(super) fn voices_path(app: &AppState) -> PathBuf {
    let assets = app.playground().files().assets();
    match app.session_id().filter(|sid| !sid.is_empty()) {
        Some(sid) => assets.join("sessions").join(sid).join(VOICES_FILE),
        None => assets.join(VOICES_FILE),
    }
}

/// For a per-session path `<assets>/sessions/<sid>/voices.json`, returns the read-only base
/// template `<assets>/voices.json` so a fresh session inherits configured default/narrator voices
/// without ever writing back to the shared file.
fn seed_voices_path(path: &Path) -> Option<PathBuf> {
    if path.file_name().and_then(|name| name.to_str()) != Some(VOICES_FILE) {
        return None;
    }
    let session_dir = path.parent()?;
    let sessions_dir = session_dir.parent()?;
    if sessions_dir.file_name().and_then(|name| name.to_str()) != Some("sessions") {
        return None;
    }
    Some(sessions_dir.parent()?.join(VOICES_FILE))
}

/// That `voice` can be sent to the supplier as a voice id.
pub(super) fn check_voice(voice: &str) -> Result<(), SpeechError> {
    let cause = if voice.trim().is_empty() {
        VoiceCause::Empty
    } else if voice.len() > MAXIMUM_VOICE_ID_BYTES {
        VoiceCause::TooLong
    } else if voice
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        VoiceCause::InvalidCharacters
    } else {
        return Ok(());
    };
    Err(SpeechError::InvalidVoice { cause })
}

/// `text` as a character id, or the refusal naming the rule.
pub(super) fn check_character(text: &str) -> Result<PersonaId, SpeechError> {
    PersonaId::new(text).map_err(|cause| SpeechError::InvalidCharacter { cause })
}

fn invalid(cause: VoicesCause) -> SpeechError {
    SpeechError::VoicesInvalid { cause }
}

impl VoiceBook {
    /// The book at `path`: empty when there is no file (for a per-session path, falls back
    /// read-only to the base `<assets>/voices.json` seed when present).
    pub(super) fn read(path: &Path) -> Result<Self, SpeechError> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if let Some(seed) = seed_voices_path(path) {
                    match std::fs::read(&seed) {
                        Ok(seed_bytes) => seed_bytes,
                        Err(seed_error) if seed_error.kind() == std::io::ErrorKind::NotFound => {
                            return Ok(Self {
                                file: VoicesFile::default(),
                            });
                        }
                        Err(seed_error) => {
                            return Err(SpeechError::VoicesUnreadable {
                                cause: IoCause::from_kind(seed_error.kind()),
                            });
                        }
                    }
                } else {
                    return Ok(Self {
                        file: VoicesFile::default(),
                    });
                }
            }
            Err(error) => {
                return Err(SpeechError::VoicesUnreadable {
                    cause: IoCause::from_kind(error.kind()),
                });
            }
        };
        if u64::try_from(bytes.len()).map_or(true, |length| length > MAXIMUM_VOICES_FILE_BYTES) {
            return Err(invalid(VoicesCause::TooLarge));
        }
        let file: VoicesFile = serde_json::from_slice(&bytes)
            .map_err(|error| invalid(VoicesCause::Malformed(BodyError::from_json(&error))))?;
        if file.voices.len() > MAXIMUM_VOICES {
            return Err(invalid(VoicesCause::TooManyVoices));
        }
        for (character, voice) in &file.voices {
            check_character(character).map_err(|_| invalid(VoicesCause::InvalidCharacterId))?;
            check_voice(voice).map_err(|_| invalid(VoicesCause::InvalidVoiceId))?;
        }
        if let Some(voice) = &file.default {
            check_voice(voice).map_err(|_| invalid(VoicesCause::InvalidDefaultVoice))?;
        }
        Ok(Self { file })
    }

    /// The default voice, if one is set.
    pub(super) fn default_voice(&self) -> Option<&str> {
        self.file.default.as_deref()
    }

    /// The voice of `character`'s own, if they have one.
    pub(super) fn voice_of(&self, character: &str) -> Option<&str> {
        self.file.voices.get(character).map(String::as_str)
    }

    /// The voices someone other than `character` speaks in: the other characters' and the
    /// default.
    pub(super) fn voices_in_use(&self, character: &str) -> Vec<&str> {
        self.file
            .voices
            .iter()
            .filter(|(other, _)| other.as_str() != character)
            .map(|(_, voice)| voice.as_str())
            .chain(self.file.default.as_deref())
            .collect()
    }

    /// The characters with a voice of their own, sorted by character.
    pub(super) fn rows(&self) -> Vec<VoiceRow> {
        self.file
            .voices
            .iter()
            .map(|(character, voice)| VoiceRow {
                character: character.clone(),
                voice: voice.clone(),
            })
            .collect()
    }

    /// The voice to speak in: `named` when the caller gives one, else the character's, else the
    /// default.
    pub(super) fn resolve(
        &self,
        character: Option<&str>,
        named: Option<&str>,
    ) -> Result<ResolvedVoice, SpeechError> {
        if let Some(voice) = named {
            check_voice(voice)?;
            return Ok(ResolvedVoice {
                id: voice.to_owned(),
                source: VoiceSource::Override,
            });
        }
        if let Some(voice) = character.and_then(|character| self.file.voices.get(character)) {
            return Ok(ResolvedVoice {
                id: voice.clone(),
                source: VoiceSource::Character,
            });
        }
        match &self.file.default {
            Some(voice) => Ok(ResolvedVoice {
                id: voice.clone(),
                source: VoiceSource::Default,
            }),
            None => Err(SpeechError::NoVoice {
                character: character.map(str::to_owned),
            }),
        }
    }
}

/// Gives `character` the voice `voice`, or takes theirs away when `voice` is `None`, and writes
/// the file whole. Blocking; the caller holds no lock.
pub(super) fn change_voice(
    path: &Path,
    character: &str,
    voice: Option<&str>,
) -> Result<VoiceChanged, SpeechError> {
    let character = check_character(character)?;
    if let Some(voice) = voice {
        check_voice(voice)?;
    }
    let _writing = VOICE_WRITES.lock();
    let mut book = VoiceBook::read(path)?;
    let before = book.file.clone();
    match voice {
        Some(voice) => {
            book.file
                .voices
                .insert(character.as_str().to_owned(), voice.to_owned());
        }
        None => {
            book.file.voices.remove(character.as_str());
        }
    }
    let changed = book.file != before;
    if changed {
        write_book(path, &book.file)?;
    }
    Ok(VoiceChanged {
        character: character.to_string(),
        has_voice: voice.is_some(),
        changed,
    })
}

/// The voice `character` speaks in after a claim: `voice` when they had none, or their own when
/// someone gave them one first, which a claim never replaces.
pub(super) struct Claimed {
    pub(super) voice: String,
    pub(super) given: bool,
}

/// Gives `character` the voice `voice` unless they have one already, and writes the file whole.
/// The check and the write are under the write lock, so a voice set while `voice` was chosen is
/// kept. Blocking; the caller holds no lock.
pub(super) fn claim_voice(
    path: &Path,
    character: &str,
    voice: &str,
) -> Result<Claimed, SpeechError> {
    let character = check_character(character)?;
    check_voice(voice)?;
    let _writing = VOICE_WRITES.lock();
    let mut book = VoiceBook::read(path)?;
    if let Some(own) = book.voice_of(character.as_str()) {
        return Ok(Claimed {
            voice: own.to_owned(),
            given: false,
        });
    }
    book.file
        .voices
        .insert(character.as_str().to_owned(), voice.to_owned());
    write_book(path, &book.file)?;
    Ok(Claimed {
        voice: voice.to_owned(),
        given: true,
    })
}

/// Replaces `character`'s stored voice with `voice` only when their current entry still matches
/// `expected` (or is absent), so a concurrent operator override is never clobbered. Blocking; the
/// caller holds no lock.
pub(super) fn replace_voice_if(
    path: &Path,
    character: &str,
    expected: &str,
    voice: &str,
) -> Result<Claimed, SpeechError> {
    let character = check_character(character)?;
    check_voice(voice)?;
    let _writing = VOICE_WRITES.lock();
    let mut book = VoiceBook::read(path)?;
    match book.voice_of(character.as_str()) {
        Some(own) if own != expected => Ok(Claimed {
            voice: own.to_owned(),
            given: false,
        }),
        Some(own) if own == voice => Ok(Claimed {
            voice: own.to_owned(),
            given: false,
        }),
        _ => {
            book.file
                .voices
                .insert(character.as_str().to_owned(), voice.to_owned());
            write_book(path, &book.file)?;
            Ok(Claimed {
                voice: voice.to_owned(),
                given: true,
            })
        }
    }
}

/// Writes `file` at `path` whole or not at all. The caller holds the write lock.
fn write_book(path: &Path, file: &VoicesFile) -> Result<(), SpeechError> {
    let mut text = serde_json::to_string_pretty(file)
        .map_err(|error| invalid(VoicesCause::Malformed(BodyError::from_json(&error))))?;
    text.push('\n');
    let (directory, name) = split(path)?;
    write_atomically(directory, name, text.as_bytes()).map_err(|error| {
        SpeechError::VoicesUnwritable {
            cause: IoCause::from_kind(error.kind()),
        }
    })
}

/// The folder and file name of `path`.
fn split(path: &Path) -> Result<(&Path, &str), SpeechError> {
    let name = path.file_name().and_then(|name| name.to_str());
    match (path.parent(), name) {
        (Some(directory), Some(name)) => Ok((directory, name)),
        _ => Err(SpeechError::VoicesUnwritable {
            cause: IoCause::InvalidData,
        }),
    }
}

#[cfg(test)]
mod session_isolation_tests {
    use std::sync::Arc;

    use super::{VOICES_FILE, VoiceBook, change_voice, voices_path};
    use crate::state::AppState;

    #[test]
    fn distinct_sessions_resolve_isolated_voices_paths_and_preserve_seed_defaults() {
        let dir = tempfile::tempdir().expect("temp dir");
        let assets = dir.path().join("assets");
        let pkg = dir.path().join("pkg");
        std::fs::create_dir_all(&assets).expect("assets dir");
        std::fs::create_dir_all(&pkg).expect("pkg dir");
        std::fs::write(
            assets.join(VOICES_FILE),
            r#"{"default":"voice-default","voices":{"narrator":"voice-narrator"}}"#,
        )
        .expect("writes seed voices");

        let log = Arc::new(crate::event_log::EventLog::default());
        let base = AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            crate::playground::PlaygroundFiles::new(assets.clone(), pkg),
        );

        assert_eq!(voices_path(&base), assets.join(VOICES_FILE));

        let sid_a = "cccccccccccccccccccccccccccccccc";
        let sid_b = "dddddddddddddddddddddddddddddddd";
        let state_a = AppState::new_for_session(
            &base,
            sid_a.to_owned(),
            assets.join("sessions").join(sid_a).join("players"),
        );
        let state_b = AppState::new_for_session(
            &base,
            sid_b.to_owned(),
            assets.join("sessions").join(sid_b).join("players"),
        );

        let path_a = voices_path(&state_a);
        let path_b = voices_path(&state_b);
        assert_ne!(path_a, path_b);
        assert_eq!(
            path_a,
            assets.join("sessions").join(sid_a).join(VOICES_FILE)
        );
        assert_eq!(
            path_b,
            assets.join("sessions").join(sid_b).join(VOICES_FILE)
        );

        // Fresh sessions inherit default/narrator from seed without mutating global voices.json.
        let seeded_a = VoiceBook::read(&path_a).expect("reads seed for session A");
        assert_eq!(seeded_a.default_voice(), Some("voice-default"));
        assert_eq!(seeded_a.voice_of("narrator"), Some("voice-narrator"));

        // Writing a character voice in session A isolates it from session B and the global file.
        change_voice(&path_a, "innkeeper", Some("voice-a-only")).expect("writes session A voice");
        assert!(path_a.exists());
        assert!(!path_b.exists());
        assert_eq!(
            VoiceBook::read(&path_a)
                .expect("reads A")
                .voice_of("innkeeper"),
            Some("voice-a-only")
        );
        assert_eq!(
            VoiceBook::read(&path_b)
                .expect("reads B")
                .voice_of("innkeeper"),
            None
        );
        assert_eq!(
            VoiceBook::read(&assets.join(VOICES_FILE))
                .expect("reads global")
                .voice_of("innkeeper"),
            None
        );
    }
}
