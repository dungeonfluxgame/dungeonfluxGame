//! Host menu choices, story chooser drafts/offers, saved adventures, TV screen, and host control routes.

use serde::{Deserialize, Serialize};

use crate::scene::VisualDisplayMode;

/// Summary of one saved adventure shown on the host's Continue screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedAdventureSummary {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub hook: String,
    pub scene_index: usize,
    pub scene_count: usize,
    #[serde(default)]
    pub place_label: String,
    pub clues_found: usize,
    pub saved_at_ms: u64,
    #[serde(default)]
    pub party_names: Vec<String>,
}

/// What the host menu offers, in the order of the TV home screen's menu (`nav:1` to `nav:5`), and
/// the way back. Sent as `SeatAction::Host`; each is refused `not_host` from a seat that is not the
/// host. The host decides what each does to the TV; the phone only names the choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostChoice {
    /// Move the TV to Continue and open the host's saved adventures chooser; refused
    /// `nothing_to_continue` when no saved adventure exists.
    Continue,
    /// Move the TV to New adventure; the host's phone then offers Free roam or Story
    /// (`SeatView::host_step`). The lobby opens with the pick.
    NewAdventure,
    /// Open the lobby on the TV, where players join with the room code.
    JoinSession,
    /// Move the TV to Characters; the phone goes to the hero step.
    Characters,
    /// Move the TV to Settings; the phone shows the host's settings.
    Settings,
    /// Take the lobby off the TV and show the home screen again; refused `game_started` once the
    /// game has started.
    Home,
    /// New adventure: play without a plotted story. Opens the lobby.
    FreeRoam,
    /// New adventure: go on to the story offers (`HostStep::Story`).
    Story,
    /// A story: the predefined one (`StoryOffers::sampler_title`). Opens the lobby.
    Sampler,
    /// A story: the first rolled plot (`StoryOffers::rolls`). Opens the lobby.
    RollA,
    /// A story: the second rolled plot. Opens the lobby.
    RollB,
    /// A story: the host's own plot points (`SeatAction::Host::text`). Opens the review screen.
    Custom,
    /// Accept the generated custom story on the review screen and open the lobby.
    AcceptStory,
    /// Rewrite the generated custom story from the same plot points on the review screen.
    RewriteStory,
    /// Draw two new rolled plots.
    Reroll,
    /// One step back in the New adventure or Continue chooser.
    Back,
    /// Pause the running story, save its full state and history, and return to the lobby.
    PauseSave,
    /// Stage a saved adventure (id in `SeatAction::Host::text`) to resume from the lobby.
    ResumeSave,
    /// Delete a saved adventure (id in `SeatAction::Host::text`).
    DeleteSave,
}

impl HostChoice {
    /// The choices of the host menu on the home screen, in the TV menu's order.
    pub const MENU: [Self; 5] = [
        Self::Continue,
        Self::NewAdventure,
        Self::JoinSession,
        Self::Characters,
        Self::Settings,
    ];

    /// Every choice.
    pub const ALL: [Self; 19] = [
        Self::Continue,
        Self::NewAdventure,
        Self::JoinSession,
        Self::Characters,
        Self::Settings,
        Self::Home,
        Self::FreeRoam,
        Self::Story,
        Self::Sampler,
        Self::RollA,
        Self::RollB,
        Self::Custom,
        Self::AcceptStory,
        Self::RewriteStory,
        Self::Reroll,
        Self::Back,
        Self::PauseSave,
        Self::ResumeSave,
        Self::DeleteSave,
    ];

    /// The closed key of the choice, as it is sent and logged.
    pub fn key(self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::NewAdventure => "new_adventure",
            Self::JoinSession => "join_session",
            Self::Characters => "characters",
            Self::Settings => "settings",
            Self::Home => "home",
            Self::FreeRoam => "free_roam",
            Self::Story => "story",
            Self::Sampler => "sampler",
            Self::RollA => "roll_a",
            Self::RollB => "roll_b",
            Self::Custom => "custom",
            Self::AcceptStory => "accept_story",
            Self::RewriteStory => "rewrite_story",
            Self::Reroll => "reroll",
            Self::Back => "back",
            Self::PauseSave => "pause_save",
            Self::ResumeSave => "resume_save",
            Self::DeleteSave => "delete_save",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|choice| choice.key() == key)
    }

    /// The label of the choice's button.
    pub fn label(self) -> &'static str {
        match self {
            Self::Continue => "Continue",
            Self::NewAdventure => "New adventure",
            Self::JoinSession => "Join session",
            Self::Characters => "Characters",
            Self::Settings => "Settings",
            Self::Home => "Back to home screen",
            Self::FreeRoam => "Free roam",
            Self::Story => "Story",
            Self::Sampler => "Predefined story",
            Self::RollA => "Rolled story 1",
            Self::RollB => "Rolled story 2",
            Self::Custom => "Generate story",
            Self::AcceptStory => "Accept story & open lobby",
            Self::RewriteStory => "Rewrite story",
            Self::Reroll => "Reroll",
            Self::Back => "Back",
            Self::PauseSave => "Pause & save",
            Self::ResumeSave => "Continue adventure",
            Self::DeleteSave => "Delete save",
        }
    }
}

/// Which screen of the host's menu the host's phone draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostStep {
    /// The host menu on the home screen; on the lobby, the lobby's own screen.
    #[default]
    Menu,
    /// New adventure: Free roam or Story.
    Kind,
    /// Story: the predefined story, two rolled plots, or the host's own plot points.
    Story,
    /// Review: inspect the generated custom story before accepting it and opening the lobby.
    Review,
    /// Continue: pick a saved adventure to resume with its full history.
    Continue,
}

/// Preview of a generated custom story shown on the host's Review screen before accepting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryDraft {
    pub prompt: String,
    pub title: String,
    pub hook: String,
    #[serde(default)]
    pub scenes: Vec<String>,
    #[serde(default)]
    pub plot_points: Vec<String>,
    #[serde(default)]
    pub cast: Vec<String>,
}

/// How the table's story stands, for the host's phone: the story the lobby shows is being
/// written, is ready, or could not be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoryState {
    /// No story is being written or kept for this adventure.
    #[default]
    Idle,
    /// The story is being written; Start waits for it (`opening_not_ready`).
    Plotting,
    Ready,
    /// The story could not be written; the host picks again.
    Failed,
}

/// What the Story step of the host's menu offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryOffers {
    /// The predefined story's title and the hook shown under it.
    pub sampler_title: String,
    pub sampler_hook: String,
    /// One line for each rolled plot, in the order of `HostChoice::RollA` and `RollB`.
    pub rolls: Vec<String>,
}

/// Which screen the TV shows now, as the seat's view says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TvScreen {
    /// The home screen with its menu: the host has not chosen what to play.
    Home,
    /// The lobby with the room code, while the table gathers.
    #[default]
    Lobby,
    /// The game has started.
    Play,
}

impl TvScreen {
    /// The closed key of the screen, as it is logged.
    pub fn key(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Lobby => "lobby",
            Self::Play => "play",
        }
    }
}

/// `path::PLAY_SEAT_HOST`'s body: the host key from the host link's `host` query value. The seat
/// is the key's holder, never named here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostClaimRequest {
    pub key: String,
}

/// `path::PLAY_SEAT_HOST`'s answer: this seat is the host (a repeat claim by the host answers the
/// same).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostClaimReply {}

/// Request to toggle room privacy (hiding join code and QR on the TV lobby for streaming).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomPrivacyRequest {
    pub private: bool,
}

/// Updated room privacy state after toggling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomPrivacyReply {
    pub private: bool,
}

/// Authenticated host route toggling the TV visual display mode (`full_frame`, `collage_pip`, or
/// `collage_strip`).
pub const PLAY_SEAT_VISUAL_MODE: &str = "/play/seat/visual-mode";

/// Request body for `POST PLAY_SEAT_VISUAL_MODE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisualModeRequest {
    pub mode: VisualDisplayMode,
}

/// Reply for `POST PLAY_SEAT_VISUAL_MODE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualModeReply {
    pub mode: VisualDisplayMode,
}
