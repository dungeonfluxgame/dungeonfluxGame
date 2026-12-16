//! Entry, room-code, identity choice, and top-level `screen_of` dispatch for the seat machine.

use super::heroes::choose_hero;
use super::lobby::seated;
use super::model::{
    JoinCard, JoinScreen, banner, button, card, loading, problem, room_header, seat_header,
};
use super::taps::SeatTap;
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::shell::{ButtonKind, EmptyState, LoadingState, Pill, PillTone};
use crate::seat::wire::RoomState;
use crate::seat::{RefusedReason, SeatMachine, SeatState};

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
