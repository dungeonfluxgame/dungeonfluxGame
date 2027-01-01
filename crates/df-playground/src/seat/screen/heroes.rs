//! Hero picker screens: browse saved heroes, manage a hero, and import a hero passport code.

use super::host::{home_screen, host_chooser};
use super::model::{JoinCard, JoinScreen, build_line, button, card, loading, problem, seat_header};
use super::taps::SeatTap;
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::shell::{ButtonKind, EmptyState, Pill, PillTone};
use crate::seat::wire::{HeroCard, HostChoice, SeatCard, TvScreen};
use crate::seat::{HeroPickerPanel, SeatMachine};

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

pub(super) fn choose_hero(
    machine: &SeatMachine,
    seat: &SeatCard,
    heroes: Option<&[HeroCard]>,
) -> JoinScreen {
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
    // Keep the sticky footer compact while always offering a way to leave the table from the
    // hero picker (`BL-09`).
    let can_return_to_lobby = seat.hero.is_some() && (seat.hero_locked || seat.plays.is_some());
    if !can_return_to_lobby && machine.table().is_some_and(|view| view.is_host) {
        screen.buttons.push(button(
            HostChoice::Home.label(),
            ButtonKind::Secondary,
            SeatTap::Host(HostChoice::Home),
        ));
    } else if !can_return_to_lobby {
        screen
            .buttons
            .push(button("Leave Table", ButtonKind::Danger, SeatTap::AskLeave));
    }
    screen.confirm = machine.confirm();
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
