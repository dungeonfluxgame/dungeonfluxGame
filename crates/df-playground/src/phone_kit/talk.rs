//! The Talk panel: who is here, whom the hero is speaking to, and the conversation so far as a
//! list of speaker and line. It is a transcript, not speech bubbles over a picture.

use serde::{Deserialize, Serialize};

use crate::lobby::model::BubbleTone;
use crate::speaker_card::PortraitCrop;

/// Someone in the scene the hero may speak to. The name is the one the hero has learned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CastMember {
    pub name: String,
    #[serde(default)]
    pub portrait: Option<String>,
    /// What the hero knows of them: "innkeeper", "a stranger in grey".
    #[serde(default)]
    pub known_as: Option<String>,
    /// Whether this person is explicitly selected (for id-keyed selection on the live Talk page).
    #[serde(default)]
    pub selected: bool,
    /// What a tap on this person's chip asks for (`PageTap::Address`), when interactive.
    #[serde(default)]
    pub action: Option<String>,
    /// The cut of `portrait` showing this person's face from a room plate. Never read from
    /// samples.
    #[serde(skip)]
    pub crop: Option<PortraitCrop>,
}

/// One line of the conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadLine {
    pub speaker: String,
    #[serde(default)]
    pub voice: BubbleTone,
    pub text: String,
    #[serde(default)]
    pub portrait: Option<String>,
    /// The cut of `portrait` showing this speaker's face from a room plate. Never read from
    /// samples.
    #[serde(skip)]
    pub crop: Option<PortraitCrop>,
}

/// A run of lines by one speaker, so the name and portrait stand once above them.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn<'a> {
    pub speaker: &'a str,
    pub voice: BubbleTone,
    pub portrait: Option<&'a str>,
    pub crop: Option<PortraitCrop>,
    pub lines: Vec<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TalkPanel {
    pub cast: Vec<CastMember>,
    /// The name of the one addressed; none means the whole room.
    pub addressing: Option<String>,
    /// What a tap on the room ("Everyone") chip asks for (`PageTap::Address(None)`), when
    /// interactive.
    #[serde(default)]
    pub room_action: Option<String>,
    /// The display name of an explicitly addressed recipient who has left the scene; when set,
    /// the Talk panel must not highlight Everyone as addressed.
    #[serde(skip)]
    pub departed_recipient: Option<String>,
    pub thread: Vec<ThreadLine>,
}

impl TalkPanel {
    /// Who the hero is speaking to, in words.
    pub fn addressing_text(&self) -> String {
        match (&self.addressing, &self.departed_recipient) {
            (Some(name), _) => format!("Speaking to {name}"),
            (None, Some(name)) if !name.is_empty() => format!("{name} has left"),
            (None, Some(_)) => "Recipient has left".to_owned(),
            (None, None) => "Speaking to the room".to_owned(),
        }
    }

    /// Whether `name` is the one addressed.
    pub fn is_addressed(&self, name: &str) -> bool {
        self.addressing.as_deref() == Some(name)
    }

    /// Whether `member` is currently addressed (explicit id selection or matching `addressing`).
    pub fn is_member_addressed(&self, member: &CastMember) -> bool {
        member.selected || self.is_addressed(&member.name)
    }

    /// Whether the whole room (no specific person) is addressed.
    pub fn is_room_addressed(&self) -> bool {
        self.addressing.is_none()
            && self.departed_recipient.is_none()
            && !self.cast.iter().any(|member| member.selected)
    }

    /// The thread as turns: neighbouring lines of one speaker are one turn.
    pub fn turns(&self) -> Vec<Turn<'_>> {
        let mut turns: Vec<Turn<'_>> = Vec::new();
        for line in &self.thread {
            match turns.last_mut() {
                Some(turn) if turn.speaker == line.speaker => turn.lines.push(&line.text),
                _ => {
                    let matched = self
                        .cast
                        .iter()
                        .find(|member| member.name.eq_ignore_ascii_case(&line.speaker));
                    let portrait = line
                        .portrait
                        .as_deref()
                        .or_else(|| matched.and_then(|member| member.portrait.as_deref()));
                    let crop = line.crop.or_else(|| matched.and_then(|member| member.crop));
                    turns.push(Turn {
                        speaker: &line.speaker,
                        voice: line.voice,
                        portrait,
                        crop,
                        lines: vec![&line.text],
                    });
                }
            }
        }
        turns
    }
}
