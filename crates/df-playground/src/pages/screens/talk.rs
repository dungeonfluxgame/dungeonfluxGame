//! Talk screen, microphone action bar, avatar lookup, and transcript scroll pinning state.

use super::PagesInput;
use super::shared::{
    blocks, button, hero_portrait_of_pages, notice, person_matching, person_named, problem,
    speakable, speaker_of,
};
use super::tap::PageTap;
use crate::phone_kit::PhonePanels;
use crate::phone_kit::page::Block;
use crate::phone_kit::shell::{ButtonKind, ButtonSpec, PillTone};
use crate::phone_kit::talk::{CastMember, TalkPanel, ThreadLine};
use crate::seat::wire::StoryLine;
use crate::speaker_card::PortraitCrop;

/// Distance from the bottom of the Talk transcript (in px) still treated as pinned to latest.
pub const TALK_SCROLL_SLACK_PX: i32 = 48;
/// The element id of the Talk page's words.
pub const TALK_FIELD_ID: &str = "pages-talk";

/// Scroll decision for the Talk transcript container after a render or tab switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TalkScrollAction {
    /// Not on the Talk page; leave scroll untouched.
    None,
    /// Scroll the Talk transcript to its newest line at the bottom.
    ScrollToBottom {
        /// Also reset the outer Talk panel scroll to top so the transcript sits in view.
        reset_page_top: bool,
    },
    /// User deliberately scrolled up into older history; preserve their scroll offset.
    Restore(i32),
}

/// Tracks Talk transcript scroll pinning across tab switches and live redraws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TalkScrollState {
    on_talk: bool,
    pinned_to_bottom: bool,
    saved_scroll_top: i32,
}

impl Default for TalkScrollState {
    fn default() -> Self {
        Self {
            on_talk: false,
            pinned_to_bottom: true,
            saved_scroll_top: 0,
        }
    }
}

impl TalkScrollState {
    /// Updates scroll pinning from a scroll event on the Talk transcript container.
    pub fn on_scroll(&mut self, scroll_top: i32, scroll_height: i32, client_height: i32) {
        if client_height <= 0 {
            return;
        }
        let gap = scroll_height
            .saturating_sub(scroll_top)
            .saturating_sub(client_height);
        self.pinned_to_bottom = gap <= TALK_SCROLL_SLACK_PX;
        self.saved_scroll_top = scroll_top.max(0);
    }

    /// Re-pins the Talk transcript to the bottom (for example after sending a new message).
    pub fn pin_to_bottom(&mut self) {
        self.pinned_to_bottom = true;
    }

    /// Decides how the Talk transcript should scroll for the currently active page.
    pub fn sync_page(&mut self, is_talk: bool) -> TalkScrollAction {
        if !is_talk {
            self.on_talk = false;
            return TalkScrollAction::None;
        }
        let entered = !self.on_talk;
        self.on_talk = true;
        if entered {
            self.pinned_to_bottom = true;
            return TalkScrollAction::ScrollToBottom {
                reset_page_top: true,
            };
        }
        if self.pinned_to_bottom {
            TalkScrollAction::ScrollToBottom {
                reset_page_top: false,
            }
        } else {
            TalkScrollAction::Restore(self.saved_scroll_top)
        }
    }
}

/// The Talk page's microphone: whether the table writes speech down, the seat's switch, and the
/// one recorder the phone has (shared with the Act page's composer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TalkMic {
    /// The table has no speech to text: no microphone shows.
    #[default]
    Unavailable,
    /// Talking by voice is turned off for this seat.
    Off,
    Ready,
    /// Recording for the Talk field.
    Recording,
    /// The recorder is asking for the microphone, writing a recording down, or in use on Act.
    Busy,
}

fn speaker_avatar(
    input: &PagesInput<'_>,
    line: &StoryLine,
) -> (Option<String>, Option<PortraitCrop>) {
    if line.you {
        if let Some(portrait) = hero_portrait_of_pages(input.pages) {
            return (Some(portrait), None);
        }
        if let Some((_, face)) = input
            .faces
            .iter()
            .find(|(id, _)| id.eq_ignore_ascii_case(input.hero))
        {
            return (Some(face.media.clone()), Some(face.crop));
        }
        return (None, None);
    }
    let Some(label) = line.speaker.as_deref() else {
        return (None, None);
    };
    let person = person_matching(input, label);
    let lookup_id = person.map_or(label, |p| p.id.as_str());
    if let Some((_, face)) = input
        .faces
        .iter()
        .find(|(id, _)| id == lookup_id || id.eq_ignore_ascii_case(label))
    {
        return (Some(face.media.clone()), Some(face.crop));
    }
    if let Some(portrait) = person.and_then(|p| p.portrait.clone()) {
        return (Some(portrait), None);
    }
    (None, None)
}

pub(super) fn talk(input: &PagesInput<'_>) -> PhonePanels {
    let thread = input
        .lines
        .iter()
        .map(|line| {
            let (speaker, voice) = speaker_of(input, line);
            let (portrait, crop) = speaker_avatar(input, line);
            ThreadLine {
                speaker,
                voice,
                text: line.text.clone(),
                portrait,
                crop,
            }
        })
        .collect::<Vec<_>>();
    let people = speakable(input);
    let addressed_person = input
        .ui
        .addressing
        .as_deref()
        .and_then(|id| person_named(input, id));
    let departed_recipient = match (&input.ui.addressing, addressed_person) {
        (Some(_), None) => Some(input.ui.addressing_name.clone().unwrap_or_default()),
        _ => None,
    };
    let addressing = addressed_person.map(|person| person.name.clone());
    let cast = people
        .iter()
        .map(|person| {
            // Their face cut from the room picture on the shared screen, else their sheet.
            let face = input.faces.iter().find(|(id, _)| *id == person.id);
            CastMember {
                name: person.name.clone(),
                portrait: face
                    .map(|(_, face)| face.media.clone())
                    .or_else(|| person.portrait.clone()),
                known_as: None,
                selected: input.ui.addressing.as_deref() == Some(person.id.as_str()),
                action: Some(PageTap::Address(Some(person.id.clone())).action()),
                crop: face.map(|(_, face)| face.crop),
            }
        })
        .collect::<Vec<_>>();
    let mut page = Vec::new();
    if people.is_empty() {
        page.push(notice(
            PillTone::Neutral,
            "No one else is here yet. When someone is near, they show up by the name you learn.",
        ));
    }
    // A line sent is said when the table next takes talk: until then it waits, as the page says.
    if input.talk_waiting > 0 {
        let waiting = match input.talk_waiting {
            1 => "1 line waiting for the next moment".to_owned(),
            count => format!("{count} lines waiting for the next moment"),
        };
        page.push(notice(PillTone::Neutral, &waiting));
    }
    page.push(Block::Field {
        label: "Message".to_owned(),
        value: input.ui.talk_draft.clone(),
        placeholder: match (&addressing, &departed_recipient) {
            (Some(name), _) => format!("Speak to {name}..."),
            (None, Some(_)) => "Choose who to address...".to_owned(),
            (None, None) => "Speak to the room...".to_owned(),
        },
        message: None,
        tall: false,
        id: Some(TALK_FIELD_ID.to_owned()),
    });
    if input.mic == TalkMic::Recording {
        page.push(notice(
            PillTone::Warn,
            "Listening. Tap Stop when you are done.",
        ));
    }
    let mut send = button("Send", ButtonKind::Primary, PageTap::Send.action());
    send.enabled = !input.ui.talk_draft.trim().is_empty() && departed_recipient.is_none();
    let mut buttons = vec![send];
    buttons.extend(mic_buttons(input.mic));
    page.push(Block::Buttons { buttons });
    if let Some(problem_block) = problem(input) {
        page.push(problem_block);
    } else if let Some(name) = &departed_recipient {
        let departed_text = if name.is_empty() {
            "That character has left — choose who to address.".to_owned()
        } else {
            format!("{name} has left — choose who to address.")
        };
        page.push(notice(PillTone::Warn, &departed_text));
    }
    PhonePanels {
        talk: Some(TalkPanel {
            cast,
            addressing,
            room_action: Some(PageTap::Address(None).action()),
            departed_recipient,
            thread,
        }),
        ..blocks(page)
    }
}

/// The Talk page's microphone action button (matching Act's unified composer); voice-enable
/// settings live in More -> Table rather than crowding the per-message action bar.
fn mic_buttons(mic: TalkMic) -> Vec<ButtonSpec> {
    let speak = |label: &str| button(label, ButtonKind::Secondary, PageTap::Mic.action());
    let cancel = button("Cancel", ButtonKind::Secondary, PageTap::MicCancel.action());
    match mic {
        TalkMic::Unavailable => Vec::new(),
        TalkMic::Off => vec![button(
            "Voice off",
            ButtonKind::Secondary,
            PageTap::Speaking(true).action(),
        )],
        TalkMic::Ready => vec![speak("Mic")],
        TalkMic::Recording => vec![speak("Stop"), cancel],
        TalkMic::Busy => vec![
            ButtonSpec {
                enabled: false,
                reason: Some("Transcribing...".to_owned()),
                ..speak("Mic")
            },
            cancel,
        ],
    }
}
