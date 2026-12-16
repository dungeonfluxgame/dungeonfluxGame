//! Frame judging and display settings (`persona/frames.json`), built-in defaults, validation, and
//! disk loading.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::dev_http::BodyError;
use crate::io_cause::IoCause;
use crate::persona::emotions::EMOTIONS_DIRECTORY;
use crate::state::AppState;

use super::types::FrameError;

/// The file of the frame settings, in the persona folder of the playground.
const FRAMES_FILE: &str = "frames.json";

/// The built-in shot of an inspection.
const INSERT_SHOT: &str = "insert";

/// The shot id of a declared action's plate: its framing is `show.declare_framing`, not one of the
/// closed list a judge picks from.
pub(super) const DECLARED_SHOT: &str = "declared";

/// How frames are judged and made: the gate (above it a new frame is made), the closed list of
/// change kinds, the scale the model scores by, the rule an edited frame follows, and the camera
/// shots a frame may take.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameConfig {
    /// The change, in percent, above which a new frame is made.
    pub gate_percent: u8,
    /// The closed list of change kinds the judge may name.
    pub kinds: Vec<String>,
    /// What each percentage means, as the judge scores by it.
    pub scale: Vec<String>,
    /// How an edited frame keeps the picture it edits.
    pub edit_rule: String,
    /// The camera shots a frame may take.
    pub shots: Vec<FrameShot>,
    /// The shot a new inspection takes, one of `shots`; without it an inspection is judged like
    /// any other change.
    #[serde(default)]
    pub inspect_shot: Option<String>,
    /// How frames are shown, read by the frame watch: timings and the words of an insert.
    #[serde(default)]
    pub show: ShowSettings,
}

/// How the frame watch shows what it makes, data so it can change without a rebuild.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowSettings {
    /// The least time a picture stays up before another replaces it, in seconds.
    pub minimum_shown_seconds: u64,
    /// How long an insert stays up before the room comes back, in seconds (a command's
    /// `insert_hold=` replaces it).
    pub insert_hold_seconds: u64,
    /// How long an emergency plate (a declared action) stays up before the room's plates go on, in
    /// seconds (a command's `declare_hold=` replaces it).
    #[serde(default = "default_declare_hold_seconds")]
    pub declare_hold_seconds: u64,
    /// How the camera frames a declared action: the person at work, what their hands do in the
    /// foreground and the place behind them.
    #[serde(default = "default_declare_framing")]
    pub declare_framing: String,
    /// How often `persona watch` starts a new frame of the room even when nothing triggered, in
    /// seconds, on slots counted from the watch's start; 0 makes none on the schedule (a command's
    /// `every=` replaces it). A settings file written before it has the built-in value.
    #[serde(default = "default_every_seconds")]
    pub every_seconds: u64,
    /// What the keeper of an item is asked about it before an insert of it (the item's name is
    /// given after it), for the coverage judge and the backfill engine.
    pub detail_topic: String,
    /// What comes before the keeper's details in the insert's picture prompt.
    pub detail_lead: String,
}

/// The built-in `show.every_seconds`: a new plate every 60 seconds, long enough to take in a
/// whole plate (faces, what is in sight, a clue) and short enough that the room keeps moving while
/// the talk is slow; runtime-adjustable via `POST /dev/persona/frame/every`.
pub(super) fn default_every_seconds() -> u64 {
    60
}

/// The built-in `show.declare_hold_seconds`: as long as an insert, long enough to read the action
/// off the picture while the words are still fresh.
fn default_declare_hold_seconds() -> u64 {
    20
}

/// The built-in `show.declare_framing`.
fn default_declare_framing() -> String {
    concat!(
        "a medium-wide shot at eye level, the person at work at the centre with their hands and ",
        "what they hold in plain view and the place behind them"
    )
    .to_owned()
}

impl Default for ShowSettings {
    fn default() -> Self {
        Self {
            minimum_shown_seconds: 8,
            insert_hold_seconds: 20,
            declare_hold_seconds: default_declare_hold_seconds(),
            declare_framing: default_declare_framing(),
            every_seconds: default_every_seconds(),
            detail_topic: concat!(
                "The making of the item named below, and how it looks up close as its maker ",
                "would point it out: each of its parts, its marks and their colour, its finish."
            )
            .to_owned(),
            detail_lead: "Up close, as its maker knows it:".to_owned(),
        }
    }
}

/// One camera shot a frame may take: its id, and how it looks, as the picture is told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameShot {
    pub id: String,
    pub look: String,
}

impl Default for FrameConfig {
    fn default() -> Self {
        Self {
            gate_percent: 25,
            kinds: ["expression", "pose", "position", "item", "prop", "light"]
                .map(str::to_owned)
                .to_vec(),
            scale: [
                "0: nothing visible changed.",
                "10: one face changed expression.",
                "25: a few faces changed.",
                "30: one person moved, changed pose, or picked up or put down something.",
                concat!(
                    "40: two people moved or changed pose, or one moved and someone took or gave ",
                    "something."
                ),
                "50: several people changed pose or hold new things, or someone came or left.",
                "100: a different scene.",
            ]
            .map(str::to_owned)
            .to_vec(),
            edit_rule: concat!(
                "Edit this picture. Keep the place, the light, every person's face, hair, ",
                "build and clothes exactly as they are; the camera may move to the shot asked ",
                "for; change only what the scene now says is different.",
            )
            .to_owned(),
            shots: vec![
                FrameShot {
                    id: "two-shot".to_owned(),
                    look:
                        "an intimate medium two-shot of the two people at the heart of the moment"
                            .to_owned(),
                },
                FrameShot {
                    id: "close-up".to_owned(),
                    look: concat!(
                        "a close-up on the face of whoever was just hit hardest by what happened ",
                        "or was said, filling the frame, to land a feeling"
                    )
                    .to_owned(),
                },
                FrameShot {
                    id: "extreme-close-up".to_owned(),
                    look: "an extreme close-up on eyes, lips or hands, for a charged beat"
                        .to_owned(),
                },
                FrameShot {
                    id: "over-the-shoulder".to_owned(),
                    look:
                        "an over-the-shoulder shot from behind one person toward the other's face"
                            .to_owned(),
                },
                FrameShot {
                    id: "telephoto".to_owned(),
                    look: concat!(
                        "a long telephoto shot from across the room, the pair compressed and ",
                        "isolated in a blur of crowd",
                    )
                    .to_owned(),
                },
                FrameShot {
                    id: "wide".to_owned(),
                    look: "a wide shot of the whole room, to show the crowd and where everyone is"
                        .to_owned(),
                },
                FrameShot {
                    id: "dutch-angle".to_owned(),
                    look: "a tilted Dutch angle, for tension, unease or drunken chaos".to_owned(),
                },
                FrameShot {
                    id: "low-angle".to_owned(),
                    look: "a low angle looking up, so someone looms proud or threatening"
                        .to_owned(),
                },
                FrameShot {
                    id: "high-angle".to_owned(),
                    look: "a high angle looking down, so someone looks small, lost or overwhelmed"
                        .to_owned(),
                },
                FrameShot {
                    id: INSERT_SHOT.to_owned(),
                    look: concat!(
                        "an insert shot: the camera moves in until the one item looked at fills ",
                        "the whole frame edge to edge, sharp and lit to show its craft, nobody's ",
                        "face in view"
                    )
                    .to_owned(),
                },
            ],
            inspect_shot: Some(INSERT_SHOT.to_owned()),
            show: ShowSettings::default(),
        }
    }
}

impl FrameConfig {
    fn check(&self) -> Result<(), FrameError> {
        if self.gate_percent > 100 {
            return Err(FrameError::InvalidSettings {
                reason: "gate_percent is above 100".to_owned(),
            });
        }
        if self.kinds.is_empty() || self.kinds.iter().any(|kind| !plain_id(kind)) {
            return Err(FrameError::InvalidSettings {
                reason: "kinds must be one or more ids of lowercase letters and '-'".to_owned(),
            });
        }
        if self.shots.is_empty()
            || self
                .shots
                .iter()
                .any(|shot| !plain_id(&shot.id) || shot.look.trim().is_empty())
        {
            return Err(FrameError::InvalidSettings {
                reason: "shots must be one or more, each an id and a look".to_owned(),
            });
        }
        if let Some(shot) = &self.inspect_shot
            && !self.shots.iter().any(|listed| listed.id == *shot)
        {
            return Err(FrameError::InvalidSettings {
                reason: format!("inspect_shot '{shot}' is not one of the shots"),
            });
        }
        if self.judged_shots().next().is_none() {
            return Err(FrameError::InvalidSettings {
                reason: "shots must hold one besides inspect_shot".to_owned(),
            });
        }
        if self.show.declare_framing.trim().is_empty() {
            return Err(FrameError::InvalidSettings {
                reason: "show.declare_framing must not be empty".to_owned(),
            });
        }
        if self.show.detail_topic.trim().is_empty() || self.show.detail_lead.trim().is_empty() {
            return Err(FrameError::InvalidSettings {
                reason: "show.detail_topic and show.detail_lead must not be empty".to_owned(),
            });
        }
        if self.edit_rule.trim().is_empty() {
            return Err(FrameError::InvalidSettings {
                reason: "edit_rule is empty".to_owned(),
            });
        }
        Ok(())
    }

    /// The shots the judge chooses from: every shot but the inspection's, which code takes for a
    /// new inspection only (run 58: the judge took the insert for a gated frame, and the room
    /// then came back to a close-up).
    pub(super) fn judged_shots(&self) -> impl Iterator<Item = &FrameShot> {
        self.shots
            .iter()
            .filter(|shot| self.inspect_shot.as_deref() != Some(shot.id.as_str()))
    }
}

fn plain_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
}

/// The frame settings file of the host's playground.
pub(super) fn frames_path(app: &AppState) -> PathBuf {
    app.playground()
        .files()
        .assets()
        .join(EMOTIONS_DIRECTORY)
        .join(FRAMES_FILE)
}

/// The frame settings in the file at `path`; the built-in ones when there is no file.
pub(in crate::persona) fn read_frames(path: &Path) -> Result<FrameConfig, FrameError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(FrameConfig::default());
        }
        Err(error) => {
            return Err(FrameError::SettingsUnreadable {
                cause: IoCause::from_kind(error.kind()),
            });
        }
    };
    let config: FrameConfig =
        serde_json::from_str(&text).map_err(|error| FrameError::InvalidSettings {
            reason: BodyError::from_json(&error).to_string(),
        })?;
    config.check()?;
    Ok(config)
}
