//! The join screens as the phone draws them: one `JoinScreen` for each state of the seat machine,
//! in the phone kit's regions (header, status, a scrolling body, a dock of buttons). The words and
//! the taps are decided here, so native tests cover them; `view::seat` only draws the result.

use crate::look::studio::{LookViewer, ViewItem};
use crate::look::wire::PackStatus;
use crate::phone_kit::act::ActionCard;
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::page::{Block, Row, Stat};
use crate::phone_kit::shell::{ButtonKind, EmptyState, LoadingState, PhoneHeader, Pill, PillTone};
use crate::scene::VisualDisplayMode;
use crate::seat::wire::{
    DayEnd, HeroCard, HostChoice, HostStep, LobbyStep, RoomState, SeatCard, SeatHeroProfile,
    SeatView, StoryState, TableHero, TablePlayer, TableStage, TvScreen,
};
use crate::seat::{HeroPickerPanel, RefusedReason, SeatMachine, SeatState};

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

/// The room at the top of the first screens: the adventure's picture and name, who has joined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomBanner {
    pub title: String,
    pub picture: Option<String>,
    pub players: Vec<String>,
}

/// A tappable card (a way in, a friend, a hero): the kit's action card, a pill beside it and its
/// tap.
#[derive(Debug, Clone, PartialEq)]
pub struct JoinCard {
    pub card: ActionCard,
    /// A face shown in the card's mark: a hero's headshot.
    pub picture: Option<String>,
    pub mark: Option<Pill>,
    pub tap: SeatTap,
}

/// A button of the dock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinButton {
    pub label: String,
    pub kind: ButtonKind,
    pub tap: SeatTap,
}

/// One join screen.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JoinScreen {
    pub header: Option<PhoneHeader>,
    pub status: Option<Pill>,
    pub room: Option<RoomBanner>,
    pub heading: Option<String>,
    pub lead: Option<String>,
    pub cards: Vec<JoinCard>,
    /// Compact secondary buttons paired by index with `cards` (for example, per-hero `Manage`).
    pub card_actions: Vec<JoinButton>,
    /// Who is at the table, as pills that wrap.
    pub roster: Vec<Pill>,
    /// Whether a text field is shown (guest name, hero picker/passport input, or custom story).
    pub name_field: bool,
    /// The text field's label when it asks for something other than the guest's name; `None` is
    /// the name's.
    pub field_label: Option<String>,
    /// The text field's placeholder when it differs from the guest name's default (`"Your name"`).
    pub field_placeholder: Option<String>,
    /// Whether the text field is a multi-line textarea (used for custom story premise & plot
    /// points); `false` renders a single-line text input.
    pub field_multiline: bool,
    /// Compact action buttons rendered inside the scrolling body (keeping the sticky dock slim).
    pub body_buttons: Vec<JoinButton>,
    pub empty: Option<EmptyState>,
    pub loading: Option<LoadingState>,
    /// The host's sentence for a refusal of this screen.
    pub notice: Option<Pill>,
    pub buttons: Vec<JoinButton>,
    /// Prominent back/navigation button shown at the very top of the scrolling body, when needed.
    pub top_button: Option<JoinButton>,
    /// Phone kit page blocks (stat tiles, ability scores, sheet detail rows) shown in the body.
    pub blocks: Vec<Block>,
    /// The player's own hero, large, on the lobby screen.
    pub showcase: Option<Showcase>,
    /// The other players at the table, as small cards.
    pub table: Vec<TableCard>,
    /// A picture of the player's hero open full screen (`lobby_viewer`).
    pub viewer: Option<LookViewer>,
    /// High-stakes lobby action awaiting explicit user confirmation.
    pub confirm: Option<crate::phone_kit::nav::MoreConfirm>,
    /// Current table session compute balance in micro-USD (shown in the compute confirm sheet).
    pub session_pool_micro_usd: Option<u64>,
    /// Whether the seat's connection to the table is currently down (shows `.ph-link` banner).
    pub link_down: bool,
}

/// The player's own hero on the lobby screen: the ready picture (the portrait while it is made),
/// the name, species and class, and the seat's ready state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Showcase {
    pub picture: Option<String>,
    pub name: String,
    pub build: String,
    pub ready: bool,
    /// The ready picture is being made: the portrait shows with the loader.
    pub making: bool,
    /// What a tap on the picture asks for: it opens full screen.
    pub action: Option<String>,
    /// Optional tap to open this hero's public profile inspector while waiting in the lobby.
    pub inspect: Option<SeatTap>,
}

/// Another player at the table: their hero's picture, their name, ready state, and optional tap
/// to inspect their public hero profile while waiting in the lobby.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableCard {
    pub name: String,
    pub picture: Option<String>,
    pub ready: bool,
    pub away: bool,
    /// Subtle affordance under the status (`"Tap to view"` or `"Choosing a hero..."`).
    pub hint: Option<String>,
    /// Tap opening the seated hero's public profile inspector, or `None` while choosing.
    pub tap: Option<SeatTap>,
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

/// A key with its first letter capital: a species or class as a player reads it.
fn titled(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// A hero's species and class as every hero card says them: "Elf · Ranger".
fn build_line(species: &str, class: &str) -> String {
    format!("{} \u{b7} {}", titled(species), titled(class))
}

/// The pictures of a hero the lobby's viewer steps through: ready, portrait, then the sheet.
fn hero_pictures(hero: &TableHero) -> Vec<(String, &'static str)> {
    [
        (hero.pack.ready.picture(), "Ready"),
        (hero.pack.portrait.picture(), "Portrait"),
        (hero.portrait.as_deref(), "Kept look"),
        (hero.pack.headshot.picture(), "Headshot"),
        (hero.pack.sheet.picture(), "Reference sheet"),
    ]
    .into_iter()
    .filter_map(|(picture, label)| Some((picture?.to_owned(), label)))
    .collect()
}

fn own_hero(view: &SeatView) -> Option<&TableHero> {
    view.players
        .iter()
        .find(|player| player.you)
        .and_then(|player| player.hero.as_ref())
}

/// The play screen's header for a seated phone: the player's own hero, never the scenario's.
#[derive(Debug, Clone, PartialEq)]
pub struct HeroHeader {
    pub header: PhoneHeader,
    /// What a tap on it asks for: the hero's portrait open full screen (the lobby's viewer).
    pub action: Option<String>,
}

/// The header of the play screen for `view`: the hero's face in the medallion (the headshot made
/// at lock-in, or the approved portrait), their name, and species and class; a tap opens the
/// approved portrait full screen. `None` before the player chose a hero.
pub fn hero_header(view: &SeatView) -> Option<HeroHeader> {
    let hero = own_hero(view)?;
    Some(HeroHeader {
        header: PhoneHeader {
            name: hero.name.clone(),
            subtitle: Some(build_line(&hero.species, &hero.class)),
            // The headshot made at lock-in fits the medallion; the approved portrait stands in
            // until it is ready.
            portrait: hero
                .pack
                .headshot
                .picture()
                .map(str::to_owned)
                .or_else(|| hero.portrait.clone()),
            hp: None,
        },
        action: hero
            .portrait
            .clone()
            .map(|picture| LobbyTap::View(picture).action()),
    })
}

/// Prefer the local roster entry so the hero badge, ready count and toggle agree.
fn own_ready(view: &SeatView) -> bool {
    view.players
        .iter()
        .find(|player| player.you)
        .map_or(view.ready, |player| player.ready)
}

fn showcase(view: &SeatView) -> Option<Showcase> {
    let own = view.players.iter().find(|player| player.you)?;
    let hero = own.hero.as_ref()?;
    let picture = hero
        .pack
        .ready
        .picture()
        .map(str::to_owned)
        .or_else(|| hero.portrait.clone());
    let inspect = view
        .hero_profile(own.seat, Some(hero.id))
        .map(|profile| SeatTap::InspectHero(profile.hero_id));
    Some(Showcase {
        action: picture
            .clone()
            .map(|picture| LobbyTap::View(picture).action()),
        picture,
        name: hero.name.clone(),
        build: build_line(&hero.species, &hero.class),
        ready: own_ready(view),
        making: hero.pack.ready == PackStatus::Pending,
        inspect,
    })
}

fn table_cards(view: &SeatView, exclude_hero: Option<u64>) -> Vec<TableCard> {
    view.players
        .iter()
        .filter(|player| !player.you)
        .filter(|player| {
            exclude_hero.is_none_or(|id| player.hero.as_ref().map(|hero| hero.id) != Some(id))
        })
        .map(|player| {
            let hero_id = player.hero.as_ref().map(|hero| hero.id);
            let tap = view
                .hero_profile(player.seat, hero_id)
                .map(|profile| SeatTap::InspectHero(profile.hero_id));
            let hint = if tap.is_some() {
                Some("Tap to view".to_owned())
            } else if player.present && player.hero.is_none() {
                Some("Choosing a hero...".to_owned())
            } else {
                None
            };
            TableCard {
                name: player
                    .hero
                    .as_ref()
                    .map_or_else(|| player.name.clone(), |hero| hero.name.clone()),
                picture: player.hero.as_ref().and_then(|hero| {
                    hero.pack
                        .headshot
                        .picture()
                        .map(str::to_owned)
                        .or_else(|| hero.portrait.clone())
                }),
                ready: player.ready,
                away: !player.present,
                hint,
                tap,
            }
        })
        .collect()
}

/// The lobby's viewer on `picture`, one of the pictures of the player's own hero or a seated
/// party-mate's hero.
pub fn lobby_viewer(view: &SeatView, picture: &str) -> Option<LookViewer> {
    let pictures = own_hero(view)
        .map(hero_pictures)
        .filter(|list| list.iter().any(|(known, _)| known == picture))
        .or_else(|| {
            view.players
                .iter()
                .filter_map(|player| player.hero.as_ref())
                .map(hero_pictures)
                .find(|list| list.iter().any(|(known, _)| known == picture))
        })?;
    let index = pictures.iter().position(|(known, _)| known == picture)?;
    let step = |at: Option<usize>| {
        at.and_then(|at| pictures.get(at))
            .map(|(picture, _)| LobbyTap::View(picture.clone()).action())
    };
    let (_, label) = pictures.get(index)?;
    Some(LookViewer {
        previous: step(index.checked_sub(1)),
        next: step(index.checked_add(1)),
        item: ViewItem {
            picture: picture.to_owned(),
            label: (*label).to_owned(),
            buttons: Vec::new(),
        },
        index,
        count: pictures.len(),
        close: LobbyTap::Close.action(),
    })
}

fn card(title: &str, text: Option<&str>, tap: SeatTap) -> JoinCard {
    JoinCard {
        card: ActionCard {
            label: title.to_owned(),
            explain: text.map(str::to_owned),
            glyph: None,
            lit: false,
        },
        picture: None,
        mark: None,
        tap,
    }
}

fn button(label: &str, kind: ButtonKind, tap: SeatTap) -> JoinButton {
    JoinButton {
        label: label.to_owned(),
        kind,
        tap,
    }
}

fn loading(text: &str) -> Option<LoadingState> {
    Some(LoadingState {
        text: text.to_owned(),
    })
}

fn room_title(machine: &SeatMachine) -> String {
    machine
        .room()
        .and_then(|room| room.adventure.clone())
        .unwrap_or_else(|| "Tonight's table".to_owned())
}

/// The adventure at the top of a screen before the player is seated.
fn room_header(machine: &SeatMachine) -> PhoneHeader {
    PhoneHeader {
        name: room_title(machine),
        subtitle: Some("Joining the table".to_owned()),
        portrait: machine.room().and_then(|room| room.picture.clone()),
        hp: None,
    }
}

/// The player at the top of a screen once seated.
fn seat_header(machine: &SeatMachine, seat: &SeatCard) -> PhoneHeader {
    PhoneHeader {
        name: seat.name.clone(),
        subtitle: Some(room_title(machine)),
        portrait: None,
        hp: None,
    }
}

fn banner(machine: &SeatMachine) -> Option<RoomBanner> {
    let room = machine.room()?;
    Some(RoomBanner {
        title: room_title(machine),
        picture: room.picture.clone(),
        players: room.players.clone(),
    })
}

fn problem(machine: &SeatMachine) -> Option<Pill> {
    machine.problem().map(|text| Pill {
        text: text.to_owned(),
        tone: PillTone::Danger,
        glyph: Some(PhoneGlyph::Warning),
    })
}

/// "Room code": asked before a new way in (Guest, Friend, Sign in), unless the link carried it.
/// `problem` says why the last code was not taken. The page draws the code field into it.
pub fn code_screen(machine: &SeatMachine, problem: Option<&str>) -> JoinScreen {
    JoinScreen {
        header: Some(room_header(machine)),
        heading: Some("Room code".to_owned()),
        lead: Some("Type the code shown on the table's screen.".to_owned()),
        notice: problem.map(|text| Pill {
            text: text.to_owned(),
            tone: PillTone::Danger,
            glyph: Some(PhoneGlyph::Warning),
        }),
        buttons: vec![
            button("Next", ButtonKind::Primary, SeatTap::EnterCode),
            button("Scan QR code", ButtonKind::Secondary, SeatTap::ScanQr),
        ],
        ..JoinScreen::default()
    }
}

fn who_are_you(machine: &SeatMachine) -> JoinScreen {
    let mut cards = Vec::new();
    if let Some(seat) = machine.returning() {
        let mut returning = card(
            &format!("Continue as {}", seat.name),
            Some("Back to your seat at this table."),
            SeatTap::Continue,
        );
        returning.card.lit = true;
        cards.push(returning);
    }
    cards.push(card(
        "Play as a guest",
        Some("No account. Your heroes stay in this phone's browser; clearing it loses them."),
        SeatTap::Guest,
    ));
    cards.push(card(
        "A friend of this table",
        Some("Pick your name from the host's friends; the host lets you in."),
        SeatTap::Friend,
    ));
    cards.push(card(
        "Sign in",
        Some("Play with your own account."),
        SeatTap::SignIn,
    ));
    let gathering = machine
        .room()
        .is_none_or(|room| room.state == RoomState::Gathering);
    JoinScreen {
        room: banner(machine),
        status: (!gathering).then(|| Pill {
            text: "The game has started".to_owned(),
            tone: PillTone::Warn,
            glyph: None,
        }),
        heading: Some("Who are you?".to_owned()),
        cards,
        notice: problem(machine),
        ..JoinScreen::default()
    }
}

fn friends_screen(machine: &SeatMachine) -> JoinScreen {
    let cards: Vec<JoinCard> = machine
        .friends()
        .iter()
        .map(|friend| card(&friend.name, None, SeatTap::PickFriend(friend.id)))
        .collect();
    let empty = cards.is_empty().then(|| EmptyState {
        title: "No friends here yet".to_owned(),
        text: "Ask the host to add your name to this table's friends.".to_owned(),
        glyph: Some(PhoneGlyph::Hero),
    });
    JoinScreen {
        header: Some(room_header(machine)),
        heading: Some("Which friend are you?".to_owned()),
        cards,
        empty,
        notice: problem(machine),
        ..JoinScreen::default()
    }
}

fn hero_card(hero: &HeroCard) -> JoinCard {
    let mut subtitle = build_line(&hero.species, &hero.class);
    if !hero.chronicle.is_empty() {
        let count = hero.chronicle.len();
        let word = if count == 1 { "tale" } else { "tales" };
        subtitle.push_str(&format!(" · {count} {word}"));
    }
    if hero.carry_over.gold_cp >= 100 {
        subtitle.push_str(&format!(" · {} gp", hero.carry_over.gold_cp / 100));
    }
    if !hero.carry_over.items.is_empty() {
        let count = hero.carry_over.items.len();
        let word = if count == 1 { "item" } else { "items" };
        subtitle.push_str(&format!(" · {count} {word}"));
    }
    if !hero.fears_and_scars.is_empty() {
        let count = hero.fears_and_scars.len();
        let word = if count == 1 { "scar" } else { "scars" };
        subtitle.push_str(&format!(" · {count} {word}"));
    }
    JoinCard {
        // The headshot made at lock-in, else the approved portrait.
        picture: hero
            .pack
            .headshot
            .picture()
            .map(str::to_owned)
            .or_else(|| hero.portrait.clone()),
        mark: Some(Pill {
            text: "Play this hero".to_owned(),
            tone: PillTone::Accent,
            glyph: None,
        }),
        ..card(&hero.name, Some(&subtitle), SeatTap::PlayHero(hero.id))
    }
}

/// The privacy buttons: the host's settings, for the host only.
fn privacy_button(view: &SeatView) -> JoinButton {
    if view.room_private {
        button(
            "Show join code & QR",
            ButtonKind::Secondary,
            SeatTap::RoomPrivacy(false),
        )
    } else {
        button(
            "Hide join code (streaming)",
            ButtonKind::Secondary,
            SeatTap::RoomPrivacy(true),
        )
    }
}

/// What the TV's home screen shows now, for the seat the view is of: the host's menu, one button
/// for each choice in the TV menu's order (and the host's settings once Settings was chosen), or
/// for another seat the line that says who chooses. Drawn only from the seat's view.
fn home_screen(machine: &SeatMachine, seat: &SeatCard, view: &SeatView) -> JoinScreen {
    let mut screen = JoinScreen {
        header: Some(seat_header(machine, seat)),
        notice: problem(machine),
        ..JoinScreen::default()
    };
    if view.is_host {
        screen.heading = Some("Host menu".to_owned());
        let has_saves = !view.saved_adventures.is_empty();
        screen.buttons = HostChoice::MENU
            .into_iter()
            .map(|choice| {
                let kind = if (has_saves && choice == HostChoice::Continue)
                    || (!has_saves && choice == HostChoice::NewAdventure)
                {
                    ButtonKind::Primary
                } else {
                    ButtonKind::Secondary
                };
                button(choice.label(), kind, SeatTap::Host(choice))
            })
            .collect();
        if machine.settings() {
            screen.buttons.push(privacy_button(view));
        }
    } else {
        let hero_showcase = showcase(view);
        if hero_showcase.is_some() {
            screen.header = Some(room_header(machine));
        }
        screen.status = Some(if own_ready(view) {
            Pill {
                text: "Ready".to_owned(),
                tone: PillTone::Good,
                glyph: None,
            }
        } else {
            Pill {
                text: "Waiting".to_owned(),
                tone: PillTone::Warn,
                glyph: None,
            }
        });
        screen.heading = Some("At the table".to_owned());
        screen.lead = Some(match &view.host_name {
            Some(name) => format!("Waiting for {name} to choose what to play."),
            None => "Waiting for the host to open the adventure.".to_owned(),
        });
        screen.showcase = hero_showcase;
        screen.table = table_cards(view, None);
        if own_ready(view) && view.can_toggle_ready {
            screen.body_buttons.push(button(
                "Cancel Ready",
                ButtonKind::Secondary,
                SeatTap::Act(LobbyStep::Unready),
            ));
        }
        if seat.hero.is_some() {
            screen.body_buttons.push(button(
                "Inspect / Edit Hero",
                ButtonKind::Secondary,
                SeatTap::EditHero,
            ));
        }
        screen.body_buttons.push(button(
            "Leave Table",
            ButtonKind::Danger,
            SeatTap::AskLeave,
        ));
        screen.buttons.push(button(
            "Switch hero",
            ButtonKind::Secondary,
            SeatTap::SwitchHero,
        ));
        if !own_ready(view) && view.can_toggle_ready {
            screen.buttons.push(button(
                "I'm ready",
                ButtonKind::Primary,
                SeatTap::Act(LobbyStep::Ready),
            ));
        }
        screen.confirm = machine.confirm();
    }
    screen
}

/// The host's New adventure chooser, while one step of it is up: Free roam or Story, or the story
/// offers (also after a story could not be written, over the lobby). Drawn from the seat's view.
fn host_chooser(machine: &SeatMachine, seat: &SeatCard, view: &SeatView) -> Option<JoinScreen> {
    if !view.is_host {
        return None;
    }
    let failed = view.story_state == StoryState::Failed && view.story_offers.is_some();
    let mut screen = JoinScreen {
        header: Some(seat_header(machine, seat)),
        notice: problem(machine),
        ..JoinScreen::default()
    };
    match view.host_step {
        HostStep::Kind => {
            screen.heading = Some("New adventure".to_owned());
            screen.buttons = vec![
                button(
                    HostChoice::FreeRoam.label(),
                    ButtonKind::Primary,
                    SeatTap::Host(HostChoice::FreeRoam),
                ),
                button(
                    HostChoice::Story.label(),
                    ButtonKind::Secondary,
                    SeatTap::Host(HostChoice::Story),
                ),
            ];
        }
        HostStep::Continue => {
            screen.heading = Some("Continue adventure".to_owned());
            screen.lead =
                Some("Pick a saved adventure to continue with all history intact.".to_owned());
            if view.saved_adventures.is_empty() {
                screen.empty = Some(EmptyState {
                    title: "No saved adventures".to_owned(),
                    text: "Pause & save during play to pick up where you left off.".to_owned(),
                    glyph: Some(PhoneGlyph::Story),
                });
            } else {
                for (index, save) in view.saved_adventures.iter().enumerate() {
                    let clue_word = if save.clues_found == 1 {
                        "clue"
                    } else {
                        "clues"
                    };
                    let party = if save.party_names.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", save.party_names.join(", "))
                    };
                    let label = format!(
                        "{} — Scene {}/{} · {} {clue_word}{party}",
                        save.title, save.scene_index, save.scene_count, save.clues_found
                    );
                    screen.buttons.push(button(
                        &label,
                        if index == 0 {
                            ButtonKind::Primary
                        } else {
                            ButtonKind::Secondary
                        },
                        SeatTap::ResumeSave(index),
                    ));
                }
            }
        }
        HostStep::Review => match view.story_state {
            StoryState::Plotting => {
                screen.heading = Some("Generating your story".to_owned());
                screen.loading = loading("Writing your story from your plot points");
                if let Some(draft) = view.story_draft.as_deref()
                    && !draft.prompt.is_empty()
                {
                    screen.lead = Some(draft.prompt.clone());
                }
            }
            StoryState::Ready => {
                if let Some(draft) = view.story_draft.as_deref() {
                    screen.heading = Some(draft.title.clone());
                    let mut summary = vec![draft.hook.clone()];
                    if !draft.scenes.is_empty() {
                        summary.push(format!("Scenes: {}", draft.scenes.join(" → ")));
                    }
                    if !draft.plot_points.is_empty() {
                        summary.push(format!(
                            "Plot points:\n• {}",
                            draft.plot_points.join("\n• ")
                        ));
                    }
                    if !draft.cast.is_empty() {
                        summary.push(format!("Cast: {}", draft.cast.join(", ")));
                    }
                    screen.lead = Some(summary.join("\n\n"));
                } else {
                    screen.heading = Some("Review story".to_owned());
                    screen.lead =
                        Some("Your story is ready to accept and open the lobby.".to_owned());
                }
                screen.buttons = vec![
                    button(
                        HostChoice::AcceptStory.label(),
                        ButtonKind::Primary,
                        SeatTap::Host(HostChoice::AcceptStory),
                    ),
                    button(
                        HostChoice::RewriteStory.label(),
                        ButtonKind::Secondary,
                        SeatTap::Host(HostChoice::RewriteStory),
                    ),
                ];
            }
            StoryState::Failed | StoryState::Idle => {
                screen.heading = Some("Story could not be written".to_owned());
                screen.notice = Some(Pill {
                    text: "The story could not be written. Rewrite or edit your plot points."
                        .to_owned(),
                    tone: PillTone::Warn,
                    glyph: Some(PhoneGlyph::Warning),
                });
                screen.buttons = vec![button(
                    HostChoice::RewriteStory.label(),
                    ButtonKind::Primary,
                    SeatTap::Host(HostChoice::RewriteStory),
                )];
            }
        },
        HostStep::Story => {}
        HostStep::Menu if !failed => return None,
        HostStep::Menu => {}
    }
    if screen.heading.is_some() {
        return Some(screen);
    }
    let offers = view.story_offers.as_ref()?;
    screen.heading = Some("Story".to_owned());
    screen.lead = Some(format!(
        "{} Or enter your own premise and plot points below, generate a story, and review it \
         before starting.",
        offers.sampler_hook
    ));
    if failed {
        screen.notice = Some(Pill {
            text: "The story could not be written. Pick again.".to_owned(),
            tone: PillTone::Warn,
            glyph: Some(PhoneGlyph::Warning),
        });
    }
    screen.name_field = true;
    screen.field_label = Some("Your story & plot points".to_owned());
    screen.field_placeholder =
        Some("Enter your premise and plot points (one per line)...".to_owned());
    screen.field_multiline = true;
    screen.buttons.push(button(
        &offers.sampler_title,
        ButtonKind::Primary,
        SeatTap::Host(HostChoice::Sampler),
    ));
    for (line, choice) in offers
        .rolls
        .iter()
        .zip([HostChoice::RollA, HostChoice::RollB])
    {
        screen
            .buttons
            .push(button(line, ButtonKind::Secondary, SeatTap::Host(choice)));
    }
    for choice in [HostChoice::Custom, HostChoice::Reroll] {
        screen.buttons.push(button(
            choice.label(),
            ButtonKind::Secondary,
            SeatTap::Host(choice),
        ));
    }
    Some(screen)
}

fn choose_hero(machine: &SeatMachine, seat: &SeatCard, heroes: Option<&[HeroCard]>) -> JoinScreen {
    // The host steers the TV from its home screen before choosing a hero.
    if let Some(view) = machine.table().filter(|view| view.is_host) {
        if let Some(chooser) = host_chooser(machine, seat, view) {
            return chooser;
        }
        if view.tv_screen == TvScreen::Home {
            return home_screen(machine, seat, view);
        }
    }
    match machine.hero_panel() {
        HeroPickerPanel::Manage(hero_id) => {
            if let Some(hero) = heroes.and_then(|list| list.iter().find(|h| h.id == hero_id)) {
                return manage_hero_screen(machine, seat, hero);
            }
        }
        HeroPickerPanel::Import => return import_hero_screen(machine, seat),
        HeroPickerPanel::Browse => {}
    }
    browse_heroes_screen(machine, seat, heroes)
}

fn browse_heroes_screen(
    machine: &SeatMachine,
    seat: &SeatCard,
    heroes: Option<&[HeroCard]>,
) -> JoinScreen {
    let mut screen = JoinScreen {
        header: Some(seat_header(machine, seat)),
        heading: Some("Your hero".to_owned()),
        notice: problem(machine),
        buttons: vec![
            button("Make a new hero", ButtonKind::Primary, SeatTap::MakeHero),
            button(
                "Import hero code",
                ButtonKind::Secondary,
                SeatTap::OpenHeroImport,
            ),
        ],
        ..JoinScreen::default()
    };
    match heroes {
        None => screen.loading = loading("Finding your heroes"),
        Some([]) => {
            screen.empty = Some(EmptyState {
                title: "No heroes yet".to_owned(),
                text: "Make your first hero for this table.".to_owned(),
                glyph: Some(PhoneGlyph::Hero),
            });
        }
        Some(heroes) => {
            screen.cards = heroes.iter().map(hero_card).collect();
            screen.card_actions = heroes
                .iter()
                .map(|hero| {
                    button(
                        "Manage",
                        ButtonKind::Secondary,
                        SeatTap::OpenHeroManage(hero.id),
                    )
                })
                .collect();
        }
    }
    // Keep the sticky footer to at most 3 actions so hero cards stay prominent above it.
    // Seated players returning to browse heroes use the top-left header `← Back` button.
    let can_return_to_lobby = seat.hero.is_some() && (seat.hero_locked || seat.plays.is_some());
    if !can_return_to_lobby && machine.table().is_some_and(|view| view.is_host) {
        screen.buttons.push(button(
            HostChoice::Home.label(),
            ButtonKind::Secondary,
            SeatTap::Host(HostChoice::Home),
        ));
    }
    screen
}

fn manage_hero_screen(machine: &SeatMachine, seat: &SeatCard, hero: &HeroCard) -> JoinScreen {
    let lead = match hero.account_id.as_deref() {
        Some(account_id) => format!(
            "Linked account: {account_id}. Rename, export a passport code, or update the link \
             below."
        ),
        None => {
            "Rename this hero, export a passport code, link an account ID, or delete this hero."
                .to_owned()
        }
    };
    JoinScreen {
        header: Some(seat_header(machine, seat)),
        heading: Some(format!("Manage {}", hero.name)),
        lead: Some(lead),
        cards: vec![hero_card(hero)],
        notice: problem(machine),
        name_field: true,
        field_label: Some("New name, account ID, or exported code".to_owned()),
        field_placeholder: Some("Enter a new hero name or account ID...".to_owned()),
        field_multiline: false,
        body_buttons: vec![
            button(
                "Rename",
                ButtonKind::Secondary,
                SeatTap::RenameHero(hero.id),
            ),
            button(
                "Export code",
                ButtonKind::Secondary,
                SeatTap::ExportHero(hero.id),
            ),
            button(
                "Link account",
                ButtonKind::Secondary,
                SeatTap::LinkHeroAccount(hero.id),
            ),
            button("Delete", ButtonKind::Danger, SeatTap::DeleteHero(hero.id)),
        ],
        ..JoinScreen::default()
    }
}

fn import_hero_screen(machine: &SeatMachine, seat: &SeatCard) -> JoinScreen {
    JoinScreen {
        header: Some(seat_header(machine, seat)),
        heading: Some("Import hero code".to_owned()),
        lead: Some("Paste a DFHERO1:... passport code from another table or device.".to_owned()),
        notice: problem(machine),
        name_field: true,
        field_label: Some("Hero passport code".to_owned()),
        field_placeholder: Some("Paste hero passport code (DFHERO1:...)...".to_owned()),
        field_multiline: false,
        buttons: vec![
            button("Import", ButtonKind::Primary, SeatTap::ImportHero),
            button("Cancel", ButtonKind::Secondary, SeatTap::CloseHeroPanel),
        ],
        ..JoinScreen::default()
    }
}

/// A player of the roster: lit for this phone's own seat, marked ready, or marked away when they
/// hold a seat the table does not have now.
/// How many players are at the table and how many of them are ready. A player who holds a seat
/// but is away is not at the table, so they neither count nor hold up a start.
fn readiness(players: &[TablePlayer]) -> (usize, usize) {
    let present = players.iter().filter(|player| player.present).count();
    let ready = players
        .iter()
        .filter(|player| player.present && player.ready)
        .count();
    (present, ready)
}

/// How the lobby stands, in the players' words: only who is at the table counts.
fn lobby_lead(players: &[TablePlayer]) -> String {
    let (present, ready) = readiness(players);
    if present > 0 && ready == present {
        "Everyone is ready.".to_owned()
    } else {
        format!("Waiting for everyone to be ready: {ready} of {present} ready.")
    }
}

/// What a seat that is not the host is told about the start: who it waits for. Drawn from the
/// seat's view only; the host decides.
fn waiting_for_host(view: &SeatView) -> String {
    match &view.host_name {
        Some(name) => format!("Waiting for {name} to start the game"),
        None => "Waiting for the host to join".to_owned(),
    }
}

fn signed(value: i64) -> String {
    format!("{value:+}")
}

fn info_row(label: &str, value: String, because: Option<String>) -> Row {
    Row {
        label: label.to_owned(),
        value: Some(value),
        because,
        change: None,
        mark: None,
        picture: None,
        action: None,
    }
}

fn inspect_hero_screen(
    machine: &SeatMachine,
    seat: &SeatCard,
    view: &SeatView,
    profile: &SeatHeroProfile,
) -> JoinScreen {
    let player = view.players.iter().find(|player| {
        (profile.seat != 0 && player.seat == profile.seat)
            || player.hero.as_ref().map(|hero| hero.id) == Some(profile.hero_id)
    });
    let ready = player.is_some_and(|player| player.ready);
    let away = player.is_some_and(|player| !player.present);
    let picture = profile.portrait.clone().or_else(|| {
        player.and_then(|player| {
            player.hero.as_ref().and_then(|hero| {
                hero.pack
                    .ready
                    .picture()
                    .or_else(|| hero.pack.portrait.picture())
                    .or(hero.portrait.as_deref())
                    .or_else(|| hero.pack.headshot.picture())
                    .map(str::to_owned)
            })
        })
    });
    let status = if away {
        Pill {
            text: "Away".to_owned(),
            tone: PillTone::Neutral,
            glyph: None,
        }
    } else if ready {
        Pill {
            text: "Ready".to_owned(),
            tone: PillTone::Good,
            glyph: None,
        }
    } else {
        Pill {
            text: "Not ready".to_owned(),
            tone: PillTone::Warn,
            glyph: None,
        }
    };
    let build = format!(
        "{} · Level {}",
        build_line(&profile.species, &profile.class),
        profile.level.max(1)
    );
    let mut blocks = vec![Block::Stats {
        stats: vec![
            Stat {
                label: "HP".to_owned(),
                value: profile
                    .max_hp
                    .map_or_else(|| "—".to_owned(), |hp| hp.to_string()),
                sub: None,
                spent: false,
            },
            Stat {
                label: "AC".to_owned(),
                value: profile
                    .armor_class
                    .map_or_else(|| "—".to_owned(), |ac| ac.to_string()),
                sub: profile.armor_note.clone(),
                spent: false,
            },
            Stat {
                label: "Initiative".to_owned(),
                value: profile
                    .initiative
                    .map_or_else(|| "—".to_owned(), |init| signed(i64::from(init))),
                sub: None,
                spent: false,
            },
            Stat {
                label: "Speed".to_owned(),
                value: profile
                    .speed_feet
                    .map_or_else(|| "—".to_owned(), |feet| format!("{feet} ft")),
                sub: None,
                spent: false,
            },
        ],
    }];
    blocks.push(Block::Caption {
        text: "Ability scores".to_owned(),
    });
    if profile.ability_scores.is_empty() {
        blocks.push(Block::Rows {
            rows: vec![info_row(
                "Build in progress",
                "Stats will appear once this hero finishes their build.".to_owned(),
                None,
            )],
        });
    } else {
        blocks.push(Block::Stats {
            stats: profile
                .ability_scores
                .iter()
                .map(|ability| Stat {
                    label: ability.key.clone(),
                    value: ability.score.to_string(),
                    sub: Some(signed(i64::from(ability.modifier))),
                    spent: false,
                })
                .collect(),
        });
    }
    blocks.push(Block::Caption {
        text: "Background".to_owned(),
    });
    let mut background_rows = vec![info_row(
        "Background",
        profile
            .background
            .clone()
            .unwrap_or_else(|| "Not chosen yet".to_owned()),
        (!profile.origin_feats.is_empty())
            .then(|| format!("Origin feat: {}", profile.origin_feats.join(", "))),
    )];
    if let Some(outlook) = &profile.outlook {
        background_rows.push(info_row("Outlook", outlook.clone(), None));
    }
    blocks.push(Block::Rows {
        rows: background_rows,
    });
    blocks.push(Block::Caption {
        text: "Backstory".to_owned(),
    });
    let mut backstory_rows = Vec::new();
    if let Some(summary) = &profile.backstory_summary {
        backstory_rows.push(info_row("Summary", summary.clone(), None));
    }
    if let Some(detail) = &profile.backstory_detail {
        backstory_rows.push(info_row("Story", detail.clone(), None));
    }
    if backstory_rows.is_empty() {
        backstory_rows.push(info_row(
            "Backstory",
            "No backstory written yet.".to_owned(),
            None,
        ));
    }
    blocks.push(Block::Rows {
        rows: backstory_rows,
    });
    blocks.push(Block::Caption {
        text: "Skills, languages & gear".to_owned(),
    });
    let mut detail_rows = vec![info_row(
        "Trained skills",
        if profile.skills.is_empty() {
            "None listed yet".to_owned()
        } else {
            profile.skills.join(", ")
        },
        None,
    )];
    if !profile.languages.is_empty() {
        detail_rows.push(info_row("Languages", profile.languages.join(", "), None));
    }
    detail_rows.push(info_row(
        "Gear",
        if profile.equipment.is_empty() {
            "Starting gear pending".to_owned()
        } else {
            profile.equipment.join(", ")
        },
        None,
    ));
    blocks.push(Block::Rows { rows: detail_rows });
    JoinScreen {
        header: Some(seat_header(machine, seat)),
        status: Some(status),
        showcase: Some(Showcase {
            action: picture
                .clone()
                .map(|picture| LobbyTap::View(picture).action()),
            picture,
            name: profile.name.clone(),
            build,
            ready,
            making: false,
            inspect: None,
        }),
        blocks,
        table: table_cards(view, Some(profile.hero_id)),
        notice: problem(machine),
        ..JoinScreen::default()
    }
}

fn seated(machine: &SeatMachine, seat: &SeatCard, view: Option<&SeatView>) -> Option<JoinScreen> {
    let Some(view) = view else {
        return Some(JoinScreen {
            header: Some(seat_header(machine, seat)),
            loading: loading("Taking your seat"),
            ..JoinScreen::default()
        });
    };
    // A seat that plays a character is in play: its story and its asks are the play screen's.
    if view.stage == TableStage::Playing || view.story.is_some() {
        return None;
    }
    if let Some(chooser) = host_chooser(machine, seat, view) {
        return Some(chooser);
    }
    if view.tv_screen == TvScreen::Home {
        return Some(home_screen(machine, seat, view));
    }
    if let Some(hero_id) = machine.inspecting_hero()
        && let Some(profile) = view
            .party_profiles
            .iter()
            .find(|profile| profile.hero_id == hero_id)
    {
        return Some(inspect_hero_screen(machine, seat, view, profile));
    }
    // When a run just finished and this player has a pending end-of-run chronicle decision,
    // surface the memory preview + Keep / "It never happened" choice right at the top.
    if let Some(offer) = view.pending_chronicle.as_ref() {
        let mut choice_buttons = Vec::new();
        if !offer.earned_carry_over.is_empty() {
            choice_buttons.push(button(
                "Keep story & loot in my backstory",
                ButtonKind::Primary,
                SeatTap::ChronicleKeepAll,
            ));
            choice_buttons.push(button(
                "Keep story only",
                ButtonKind::Secondary,
                SeatTap::ChronicleKeepStory,
            ));
        } else {
            choice_buttons.push(button(
                "Keep in my backstory",
                ButtonKind::Primary,
                SeatTap::ChronicleKeepStory,
            ));
        }
        choice_buttons.push(button(
            "It never happened",
            ButtonKind::Danger,
            SeatTap::ChronicleDiscard,
        ));
        let mut lead = offer.summary.clone();
        if !offer.earned_carry_over.is_empty() {
            let gp = offer.earned_carry_over.gold_cp / 100;
            let item_count = offer.earned_carry_over.items.len();
            lead.push_str(&format!(" Carry-over gear: {gp} gp, {item_count} item(s)."));
        }
        if !offer.fears_and_scars.is_empty() {
            lead.push_str(&format!(
                " Scars & fears: {}.",
                offer.fears_and_scars.join(", ")
            ));
        }
        return Some(JoinScreen {
            header: Some(seat_header(machine, seat)),
            status: Some(Pill {
                text: "Adventure complete".to_owned(),
                tone: PillTone::Good,
                glyph: None,
            }),
            heading: Some(format!("Remember {}?", offer.title)),
            lead: Some(lead),
            buttons: choice_buttons,
            notice: problem(machine),
            ..JoinScreen::default()
        });
    }
    let mut buttons = Vec::new();
    let (present, ready) = readiness(&view.players);
    // Secondary table management buttons sit above the primary CTA so the primary Start / Ready
    // button sits lowest in the dock, directly in the thumb zone. High-stakes actions (Session
    // compute authorization and Leave the table) ALWAYS open the shared confirmation sheet first.
    buttons.push(button(
        "Switch hero",
        ButtonKind::Secondary,
        SeatTap::SwitchHero,
    ));
    buttons.push(button(
        "Add session compute",
        ButtonKind::Secondary,
        SeatTap::AskContributePool,
    ));
    if view.is_host {
        buttons.push(button(
            HostChoice::Home.label(),
            ButtonKind::Secondary,
            SeatTap::Host(HostChoice::Home),
        ));
        buttons.push(privacy_button(view));
        for other in view.players.iter().filter(|p| !p.you && p.seat != 0) {
            buttons.push(button(
                &format!("Remove {} (Seat {})", other.name, other.seat),
                ButtonKind::Danger,
                SeatTap::HostKick(other.seat),
            ));
        }
    }
    buttons.push(button(
        "Leave the table",
        ButtonKind::Danger,
        SeatTap::AskLeave,
    ));
    let mut body_buttons = Vec::new();
    if own_ready(view) && view.can_toggle_ready {
        body_buttons.push(button(
            "Cancel Ready",
            ButtonKind::Secondary,
            SeatTap::Act(LobbyStep::Unready),
        ));
    }
    if seat.hero.is_some() {
        body_buttons.push(button(
            "Inspect / Edit Hero",
            ButtonKind::Secondary,
            SeatTap::EditHero,
        ));
    }
    body_buttons.push(button(
        "Leave Table",
        ButtonKind::Danger,
        SeatTap::AskLeave,
    ));
    if view.can_toggle_ready && !own_ready(view) {
        buttons.push(button(
            "I'm ready",
            ButtonKind::Primary,
            SeatTap::Act(LobbyStep::Ready),
        ));
    }
    if view.can_start && present > 0 && ready == present {
        buttons.push(button(
            "Start Adventure",
            ButtonKind::Primary,
            SeatTap::Act(LobbyStep::Start),
        ));
    }
    let lead = if view.is_host && view.story_state == StoryState::Plotting {
        format!(
            "{} The story is still being written.",
            lobby_lead(&view.players)
        )
    } else if view.is_host {
        lobby_lead(&view.players)
    } else {
        format!("{} {}.", lobby_lead(&view.players), waiting_for_host(view))
    };
    let hero_showcase = showcase(view);
    Some(JoinScreen {
        // Avoid repeating the hero's name and portrait in both the top header and the full
        // showcase card on Lobby; show the room header when the hero showcase is present.
        header: Some(if hero_showcase.is_some() {
            room_header(machine)
        } else {
            seat_header(machine, seat)
        }),
        status: Some(if view.ready {
            Pill {
                text: "Ready".to_owned(),
                tone: PillTone::Good,
                glyph: None,
            }
        } else {
            Pill {
                text: "Not ready".to_owned(),
                tone: PillTone::Warn,
                glyph: None,
            }
        }),
        heading: Some("At the table".to_owned()),
        lead: Some(lead),
        showcase: hero_showcase,
        body_buttons,
        table: table_cards(view, None),
        // How the last day ended stays in view at the table until the next day starts; a start
        // that failed says why.
        notice: problem(machine).or_else(|| {
            let failed = view.start_problem.as_ref().map(|said| Pill {
                text: said.clone(),
                tone: PillTone::Warn,
                glyph: None,
            });
            failed.or_else(|| {
                view.day_end.map(|end| {
                    let (said, next) = end.player_words();
                    Pill {
                        text: format!("{said} {next}"),
                        tone: if end == DayEnd::Finished {
                            PillTone::Neutral
                        } else {
                            PillTone::Warn
                        },
                        glyph: None,
                    }
                })
            })
        }),
        buttons,
        confirm: machine.confirm(),
        session_pool_micro_usd: view
            .session_pool
            .as_ref()
            .map(|pool| pool.balance_micro_usd),
        ..JoinScreen::default()
    })
}

fn ended(heading: &str, lead: &str) -> JoinScreen {
    JoinScreen {
        heading: Some(heading.to_owned()),
        lead: Some(lead.to_owned()),
        buttons: vec![button("Try again", ButtonKind::Primary, SeatTap::Retry)],
        ..JoinScreen::default()
    }
}

/// The join screen for the machine's state, or `None` once the seat's table has moved on from
/// the lobby (the play screen shows then).
pub fn screen_of(machine: &SeatMachine) -> Option<JoinScreen> {
    Some(match machine.state() {
        // A room the host could not read says so while the phone asks again: never that the table
        // is not open.
        SeatState::Room => JoinScreen {
            room: banner(machine),
            loading: loading("Finding the table"),
            notice: problem(machine),
            ..JoinScreen::default()
        },
        SeatState::WhoAreYou => who_are_you(machine),
        SeatState::Guest => JoinScreen {
            header: Some(room_header(machine)),
            heading: Some("Your name".to_owned()),
            lead: Some("The name the table calls you by.".to_owned()),
            name_field: true,
            notice: problem(machine),
            buttons: vec![button(
                "Join the table",
                ButtonKind::Primary,
                SeatTap::JoinGuest,
            )],
            ..JoinScreen::default()
        },
        SeatState::Friend => friends_screen(machine),
        SeatState::SigningIn { answer } => JoinScreen {
            header: Some(room_header(machine)),
            heading: Some("Sign in".to_owned()),
            loading: answer.is_none().then(|| LoadingState {
                text: "Asking the table".to_owned(),
            }),
            notice: answer.as_ref().map(|text| Pill {
                text: text.clone(),
                tone: PillTone::Warn,
                glyph: Some(PhoneGlyph::Warning),
            }),
            ..JoinScreen::default()
        },
        SeatState::AwaitingApproval { request } => JoinScreen {
            header: Some(room_header(machine)),
            heading: Some("Waiting for the host".to_owned()),
            lead: Some(format!(
                "The host lets you in from their screen (request {request})."
            )),
            loading: loading("Waiting for the host"),
            ..JoinScreen::default()
        },
        SeatState::ChooseHero { seat, heroes } => choose_hero(machine, seat, heroes.as_deref()),
        SeatState::Creation { seat } => JoinScreen {
            header: Some(seat_header(machine, seat)),
            heading: Some("Creation comes next".to_owned()),
            lead: Some(
                "Making a hero on the phone is the next part of the table to be built.".to_owned(),
            ),
            ..JoinScreen::default()
        },
        SeatState::Seated { seat, view } => return seated(machine, seat, view.as_deref()),
        SeatState::Refused(reason) => match reason {
            RefusedReason::ByHost => ended(
                "Not this time",
                "The host did not let this phone in. Ask them, then try again.",
            ),
            RefusedReason::TableFull => ended("The table is full", "Every seat is taken."),
            RefusedReason::GameStarted => ended(
                "The game has started",
                "A new player cannot take a seat now. Ask the host.",
            ),
        },
        SeatState::RoomEnded => ended(
            "This table has ended",
            "The game at this table is over. Start a new one from the website.",
        ),
        SeatState::RoomNotOpen => ended(
            "This table isn't open yet",
            "Check back in a little while, or open it from the website.",
        ),
    })
}
