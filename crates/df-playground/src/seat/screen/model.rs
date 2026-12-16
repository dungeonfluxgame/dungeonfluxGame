//! Shared join/lobby screen data structures, hero header/viewer projections, and UI builders.

use super::taps::{LobbyTap, SeatTap};
use crate::look::studio::{LookViewer, ViewItem};
use crate::look::wire::PackStatus;
use crate::phone_kit::act::ActionCard;
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::page::Block;
use crate::phone_kit::shell::{ButtonKind, EmptyState, LoadingState, PhoneHeader, Pill, PillTone};
use crate::seat::SeatMachine;
use crate::seat::wire::{SeatCard, SeatView, TableHero};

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

/// The play screen's header for a seated phone: the player's own hero, never the scenario's.
#[derive(Debug, Clone, PartialEq)]
pub struct HeroHeader {
    pub header: PhoneHeader,
    /// What a tap on it asks for: the hero's portrait open full screen (the lobby's viewer).
    pub action: Option<String>,
}

/// A key with its first letter capital: a species or class as a player reads it.
fn titled(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// A hero's species and class as every hero card says them: "Elf · Ranger".
pub(super) fn build_line(species: &str, class: &str) -> String {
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
pub(super) fn own_ready(view: &SeatView) -> bool {
    view.players
        .iter()
        .find(|player| player.you)
        .map_or(view.ready, |player| player.ready)
}

pub(super) fn showcase(view: &SeatView) -> Option<Showcase> {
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

pub(super) fn table_cards(view: &SeatView, exclude_hero: Option<u64>) -> Vec<TableCard> {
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

pub(super) fn card(title: &str, text: Option<&str>, tap: SeatTap) -> JoinCard {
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

pub(super) fn button(label: &str, kind: ButtonKind, tap: SeatTap) -> JoinButton {
    JoinButton {
        label: label.to_owned(),
        kind,
        tap,
    }
}

pub(super) fn loading(text: &str) -> Option<LoadingState> {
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
pub(super) fn room_header(machine: &SeatMachine) -> PhoneHeader {
    PhoneHeader {
        name: room_title(machine),
        subtitle: Some("Joining the table".to_owned()),
        portrait: machine.room().and_then(|room| room.picture.clone()),
        hp: None,
    }
}

/// The player at the top of a screen once seated.
pub(super) fn seat_header(machine: &SeatMachine, seat: &SeatCard) -> PhoneHeader {
    PhoneHeader {
        name: seat.name.clone(),
        subtitle: Some(room_title(machine)),
        portrait: None,
        hp: None,
    }
}

pub(super) fn banner(machine: &SeatMachine) -> Option<RoomBanner> {
    let room = machine.room()?;
    Some(RoomBanner {
        title: room_title(machine),
        picture: room.picture.clone(),
        players: room.players.clone(),
    })
}

pub(super) fn problem(machine: &SeatMachine) -> Option<Pill> {
    machine.problem().map(|text| Pill {
        text: text.to_owned(),
        tone: PillTone::Danger,
        glyph: Some(PhoneGlyph::Warning),
    })
}

/// The privacy buttons: the host's settings, for the host only.
pub(super) fn privacy_button(view: &SeatView) -> JoinButton {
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
