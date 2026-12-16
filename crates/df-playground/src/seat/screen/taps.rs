//! Tap identifiers for join/lobby screens (`SeatTap`) and the lobby portrait viewer (`LobbyTap`).

use crate::scene::VisualDisplayMode;
use crate::seat::wire::{HostChoice, LobbyStep};

/// A tap on a join screen, carried by its element as `data-action`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeatTap {
    Continue,
    Guest,
    Friend,
    SignIn,
    Back,
    /// Join as a guest with the name in the name field.
    JoinGuest,
    PickFriend(u64),
    PlayHero(u64),
    MakeHero,
    /// Return from the seated lobby to the hero picker without leaving the table.
    SwitchHero,
    /// Reopen the seat's hero build / inspection view from the waiting lobby.
    EditHero,
    Act(LobbyStep),
    /// Start again from the room.
    Retry,
    /// Say the line of suggested card `index` of what the table asks now.
    Say(usize),
    /// Roll the dice the dungeon master called for (`SeatView::pending_roll`).
    Roll,
    /// Take the room code typed in the code field.
    EnterCode,
    /// Open the inline camera QR scanner on the room-code join screen.
    ScanQr,
    /// Close the inline camera QR scanner and release the camera stream.
    CancelScanQr,
    /// Toggle whether the TV lobby hides both the join code and QR (streaming/private room mode).
    RoomPrivacy(bool),
    /// A choice of the host menu (`SeatAction::Host`).
    Host(HostChoice),
    /// Resume saved adventure `index` from `SeatView::saved_adventures`.
    ResumeSave(usize),
    /// Delete saved adventure `index` from `SeatView::saved_adventures`.
    DeleteSave(usize),
    /// Host phone skips an AFK seat's open ask/roll (`PLAY_SEAT_HOST_SKIP`).
    HostSkip(u64),
    /// Host phone removes/kicks another seat from the table (`PLAY_SEAT_HOST_KICK`).
    HostKick(u64),
    /// Host phone launches a 3D tactical battle (`PLAY_SEAT_HOST_BATTLE`).
    HostBattleLaunch,
    /// Host phone closes an active 3D tactical battle (`PLAY_SEAT_HOST_BATTLE_FINISH`).
    HostBattleFinish,
    /// Keep end-of-run story memory AND earned carry-over loot (`PLAY_HERO_CHRONICLE`).
    ChronicleKeepAll,
    /// Keep end-of-run story memory only (`PLAY_HERO_CHRONICLE`).
    ChronicleKeepStory,
    /// Discard end-of-run story memory ("It never happened") (`PLAY_HERO_CHRONICLE`).
    ChronicleDiscard,
    /// Open the per-hero management panel for one saved hero inside `Your hero`.
    OpenHeroManage(u64),
    /// Open the hero passport import panel inside `Your hero`.
    OpenHeroImport,
    /// Return from the hero management or import panel back to the `Your hero` list.
    CloseHeroPanel,
    /// Import a portable `DFHERO1:...` hero passport (`PLAY_HERO_IMPORT`).
    ImportHero,
    /// Export a hero as a portable `DFHERO1:...` passport (`PLAY_HERO_EXPORT`).
    ExportHero(u64),
    /// Rename an owned hero (`PLAY_HERO_RENAME`).
    RenameHero(u64),
    /// Delete an owned hero (`PLAY_HERO_DELETE`).
    DeleteHero(u64),
    /// Link an owned hero and seat to a DungeonFlux account ID (`PLAY_HERO_ACCOUNT`).
    LinkHeroAccount(u64),
    /// Contribute `amount_cents` from this player's account balance to the shared session pool
    /// (`PLAY_SEAT_POOL_CONTRIBUTE`). Available to every seated player (host and non-host).
    ContributePool(u64),
    /// Inspect one seated party hero's public profile while waiting in the lobby.
    InspectHero(u64),
    /// Close the lobby hero profile inspector and return to the waiting table view.
    CloseHeroInspect,
    /// Host phone switches the TV visual display mode (`PLAY_SEAT_VISUAL_MODE`).
    VisualMode(VisualDisplayMode),
    /// Open the lobby confirmation sheet before leaving the table.
    AskLeave,
    /// Open the lobby confirmation sheet before authorizing Shared Session Compute credits.
    AskContributePool,
    /// Dismiss any open lobby confirmation sheet without acting.
    CancelConfirm,
}

const TAP_PREFIX: &str = "seat:";

impl SeatTap {
    /// The `data-action` of the tap.
    pub fn action(self) -> String {
        let word = match self {
            Self::Continue => "continue".to_owned(),
            Self::Guest => "guest".to_owned(),
            Self::Friend => "friend".to_owned(),
            Self::SignIn => "sign-in".to_owned(),
            Self::Back => "back".to_owned(),
            Self::JoinGuest => "join-guest".to_owned(),
            Self::PickFriend(id) => format!("friend-pick-{id}"),
            Self::PlayHero(id) => format!("hero-{id}"),
            Self::MakeHero => "new-hero".to_owned(),
            Self::SwitchHero => "switch-hero".to_owned(),
            Self::EditHero => "edit-hero".to_owned(),
            Self::Act(action) => format!("act-{}", action.key()),
            Self::Retry => "retry".to_owned(),
            Self::Say(index) => format!("say-{index}"),
            Self::Roll => "roll".to_owned(),
            Self::EnterCode => "enter-code".to_owned(),
            Self::ScanQr => "scan-qr".to_owned(),
            Self::CancelScanQr => "cancel-scan-qr".to_owned(),
            Self::RoomPrivacy(true) => "privacy-hide".to_owned(),
            Self::RoomPrivacy(false) => "privacy-show".to_owned(),
            Self::Host(choice) => format!("host-{}", choice.key()),
            Self::ResumeSave(index) => format!("resume-{index}"),
            Self::DeleteSave(index) => format!("delete-save-{index}"),
            Self::HostSkip(seat) => format!("host-skip-{seat}"),
            Self::HostKick(seat) => format!("host-kick-{seat}"),
            Self::HostBattleLaunch => "host-battle-launch".to_owned(),
            Self::HostBattleFinish => "host-battle-finish".to_owned(),
            Self::ChronicleKeepAll => "chronicle-keep-all".to_owned(),
            Self::ChronicleKeepStory => "chronicle-keep-story".to_owned(),
            Self::ChronicleDiscard => "chronicle-discard".to_owned(),
            Self::OpenHeroManage(id) => format!("hero-manage-{id}"),
            Self::OpenHeroImport => "hero-import-open".to_owned(),
            Self::CloseHeroPanel => "hero-panel-close".to_owned(),
            Self::ImportHero => "hero-import".to_owned(),
            Self::ExportHero(id) => format!("hero-export-{id}"),
            Self::RenameHero(id) => format!("hero-rename-{id}"),
            Self::DeleteHero(id) => format!("hero-delete-{id}"),
            Self::LinkHeroAccount(id) => format!("hero-account-{id}"),
            Self::ContributePool(cents) => format!("pool-add-{cents}"),
            Self::InspectHero(id) => format!("hero-inspect-{id}"),
            Self::CloseHeroInspect => "hero-inspect-close".to_owned(),
            Self::VisualMode(mode) => format!("visual-mode-{}", mode.key()),
            Self::AskLeave => "ask-leave".to_owned(),
            Self::AskContributePool => "ask-compute-auth".to_owned(),
            Self::CancelConfirm => "cancel-confirm".to_owned(),
        };
        format!("{TAP_PREFIX}{word}")
    }

    /// The tap a `data-action` names, or `None` for another control's.
    pub fn from_action(action: &str) -> Option<Self> {
        let word = action.strip_prefix(TAP_PREFIX)?;
        let numbered = |prefix: &str| word.strip_prefix(prefix)?.parse::<u64>().ok();
        match word {
            "continue" => Some(Self::Continue),
            "guest" => Some(Self::Guest),
            "friend" => Some(Self::Friend),
            "sign-in" => Some(Self::SignIn),
            "back" => Some(Self::Back),
            "join-guest" => Some(Self::JoinGuest),
            "new-hero" => Some(Self::MakeHero),
            "switch-hero" => Some(Self::SwitchHero),
            "edit-hero" => Some(Self::EditHero),
            "retry" => Some(Self::Retry),
            "roll" => Some(Self::Roll),
            "enter-code" => Some(Self::EnterCode),
            "scan-qr" => Some(Self::ScanQr),
            "cancel-scan-qr" => Some(Self::CancelScanQr),
            "privacy-hide" => Some(Self::RoomPrivacy(true)),
            "privacy-show" => Some(Self::RoomPrivacy(false)),
            "chronicle-keep-all" => Some(Self::ChronicleKeepAll),
            "chronicle-keep-story" => Some(Self::ChronicleKeepStory),
            "chronicle-discard" => Some(Self::ChronicleDiscard),
            "hero-import-open" => Some(Self::OpenHeroImport),
            "hero-panel-close" => Some(Self::CloseHeroPanel),
            "hero-import" => Some(Self::ImportHero),
            "hero-inspect-close" => Some(Self::CloseHeroInspect),
            "host-battle-launch" => Some(Self::HostBattleLaunch),
            "host-battle-finish" => Some(Self::HostBattleFinish),
            "ask-leave" => Some(Self::AskLeave),
            "ask-compute-auth" => Some(Self::AskContributePool),
            "cancel-confirm" => Some(Self::CancelConfirm),
            _ => numbered("friend-pick-")
                .map(Self::PickFriend)
                .or_else(|| numbered("hero-manage-").map(Self::OpenHeroManage))
                .or_else(|| numbered("hero-export-").map(Self::ExportHero))
                .or_else(|| numbered("hero-rename-").map(Self::RenameHero))
                .or_else(|| numbered("hero-delete-").map(Self::DeleteHero))
                .or_else(|| numbered("hero-account-").map(Self::LinkHeroAccount))
                .or_else(|| numbered("hero-inspect-").map(Self::InspectHero))
                .or_else(|| numbered("pool-add-").map(Self::ContributePool))
                .or_else(|| numbered("hero-").map(Self::PlayHero))
                .or_else(|| {
                    numbered("say-")
                        .and_then(|index| usize::try_from(index).ok())
                        .map(Self::Say)
                })
                .or_else(|| numbered("host-skip-").map(Self::HostSkip))
                .or_else(|| numbered("host-kick-").map(Self::HostKick))
                .or_else(|| {
                    word.strip_prefix("host-")
                        .and_then(HostChoice::from_key)
                        .map(Self::Host)
                })
                .or_else(|| {
                    numbered("resume-")
                        .and_then(|index| usize::try_from(index).ok())
                        .map(Self::ResumeSave)
                })
                .or_else(|| {
                    numbered("delete-save-")
                        .and_then(|index| usize::try_from(index).ok())
                        .map(Self::DeleteSave)
                })
                .or_else(|| {
                    word.strip_prefix("act-")
                        .and_then(LobbyStep::from_key)
                        .map(Self::Act)
                })
                .or_else(|| {
                    word.strip_prefix("visual-mode-")
                        .and_then(VisualDisplayMode::from_key)
                        .map(Self::VisualMode)
                }),
        }
    }
}

/// A tap of the lobby's full-screen viewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LobbyTap {
    View(String),
    Close,
}

const LOBBY_PREFIX: &str = "lobby:";

impl LobbyTap {
    pub fn action(&self) -> String {
        match self {
            Self::View(picture) => format!("{LOBBY_PREFIX}view:{picture}"),
            Self::Close => format!("{LOBBY_PREFIX}view-close"),
        }
    }

    /// The tap an action names, or `None` for another control's.
    pub fn from_action(action: &str) -> Option<Self> {
        match action.strip_prefix(LOBBY_PREFIX)? {
            "view-close" => Some(Self::Close),
            word => word
                .strip_prefix("view:")
                .filter(|picture| !picture.is_empty())
                .map(|picture| Self::View(picture.to_owned())),
        }
    }
}
