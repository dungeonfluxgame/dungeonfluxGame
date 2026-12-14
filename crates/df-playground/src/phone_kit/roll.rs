//! The Roll panel: the check that was called, what is at stake, any advantage, the big Roll button
//! and the result once it is in. The result is the shared screen's `RollView`, worded by the roll
//! card's own helpers (`kit::roll_card`), so a roll reads the same on the phone and the TV.

use serde::{Deserialize, Serialize};

use crate::fixture::{RollMode, RollView};
use crate::kit::roll_card::{RollCard, mode_word};

/// Action attribute on the Phone `Roll` tab's one-tap "Roll Initiative" button (`ALPHA-129`).
pub const ROLL_INITIATIVE_ACTION: &str = "seat:roll-initiative";
/// Seat endpoint that immediately launches a live 3D battle for any seated player (`ALPHA-129`).
pub const PLAY_SEAT_BATTLE_INITIATIVE: &str = "/play/seat/battle/initiative";

/// Live 3D combat launcher state rendered at the top of the Phone `Roll` tab (`ALPHA-129`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum InitiativeState {
    /// Live play with no active 3D battle: ready to launch immediately.
    #[default]
    Ready,
    /// Request is currently in flight (`POST /play/seat/battle/initiative`).
    Rolling,
    /// A 3D battle is already active on the TV / phones.
    InBattle,
    /// Last launch attempt failed; surfaces a clear status message and remains retryable.
    Failed(String),
}

/// Pure presentation model for the `Roll` tab's "Roll Initiative" CTA card (`ALPHA-129`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitiativeCard {
    pub title: &'static str,
    pub subtitle: &'static str,
    pub button_label: &'static str,
    pub enabled: bool,
    pub action: Option<&'static str>,
    pub status: Option<String>,
    pub in_battle: bool,
}

impl InitiativeCard {
    /// Builds the Roll tab's Initiative card model for live play, or `None` outside live play.
    pub fn for_live_play(in_game: bool, state: &InitiativeState) -> Option<Self> {
        if !in_game {
            return None;
        }
        Some(match state {
            InitiativeState::Ready => Self {
                title: "Roll Initiative",
                subtitle: "Start a 3D battle right now",
                button_label: "Roll Initiative",
                enabled: true,
                action: Some(ROLL_INITIATIVE_ACTION),
                status: None,
                in_battle: false,
            },
            InitiativeState::Rolling => Self {
                title: "Roll Initiative",
                subtitle: "Start a 3D battle right now",
                button_label: "Rolling initiative...",
                enabled: false,
                action: None,
                status: None,
                in_battle: false,
            },
            InitiativeState::InBattle => Self {
                title: "Battle in progress",
                subtitle: "3D combat is active on the tabletop",
                button_label: "Battle in progress",
                enabled: false,
                action: None,
                status: None,
                in_battle: true,
            },
            InitiativeState::Failed(message) => Self {
                title: "Roll Initiative",
                subtitle: "Start a 3D battle right now",
                button_label: "Roll Initiative",
                enabled: true,
                action: Some(ROLL_INITIATIVE_ACTION),
                status: Some(message.clone()),
                in_battle: false,
            },
        })
    }
}

/// Where the roll stands.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollState {
    /// The check is called; the player has not rolled.
    #[default]
    Ready,
    /// The dice are in the air.
    Rolling,
    Done(Box<RollView>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RollPanel {
    /// The check by name: "Perception check".
    pub check: String,
    /// What counts toward it: "Wisdom, proficient: +5".
    #[serde(default)]
    pub basis: Option<String>,
    /// What is at stake, in a line.
    pub stakes: String,
    #[serde(default)]
    pub mode: RollMode,
    /// Why there is an advantage or disadvantage: "You are hidden".
    #[serde(default)]
    pub mode_reason: Option<String>,
    #[serde(default)]
    pub state: RollState,
}

impl RollPanel {
    /// The label of the Roll button now.
    pub fn button_label(&self) -> String {
        match (&self.state, mode_word(self.mode)) {
            (RollState::Ready, None) => "Roll".to_owned(),
            (RollState::Ready, Some(word)) => format!("Roll with {}", word.to_lowercase()),
            (RollState::Rolling, _) => "Rolling...".to_owned(),
            (RollState::Done(_), _) => "Rolled".to_owned(),
        }
    }

    /// Whether the button can be pressed.
    pub fn can_roll(&self) -> bool {
        self.state == RollState::Ready
    }

    /// The pill under the check, or `None` for a normal roll.
    pub fn mode_pill(&self) -> Option<String> {
        let keep = match self.mode {
            RollMode::Normal => return None,
            RollMode::Advantage => "higher",
            RollMode::Disadvantage => "lower",
        };
        mode_word(self.mode).map(|word| format!("{word}: roll two, keep the {keep}"))
    }
}

/// The sum as it is read aloud, from the roll card's own terms: `14 + 3 + 2 = 19`.
pub fn sum_text(view: &RollView) -> String {
    let card = RollCard::from(view);
    let mut text = String::new();
    for (index, term) in card.terms().iter().enumerate() {
        match (index, term.negative) {
            (0, false) => {}
            (0, true) => text.push('-'),
            (_, false) => text.push_str(" + "),
            (_, true) => text.push_str(" - "),
        }
        text.push_str(&term.number);
    }
    format!("{text} = {}", card.total_text())
}

/// Which dice were rolled and which counted, or `None` when every die counted.
pub fn kept_text(view: &RollView) -> Option<String> {
    if view.dice.iter().all(|die| die.kept) {
        return None;
    }
    let faces = |kept: Option<bool>| -> Vec<String> {
        view.dice
            .iter()
            .filter(|die| kept.is_none_or(|wanted| die.kept == wanted))
            .map(|die| die.face.to_string())
            .collect()
    };
    Some(format!(
        "Rolled {}, kept {}",
        faces(None).join(" and "),
        faces(Some(true)).join(" and ")
    ))
}
