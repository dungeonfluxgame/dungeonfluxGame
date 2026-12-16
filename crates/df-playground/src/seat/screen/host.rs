//! Host menu, New Adventure / Story / Review / Continue choosers, and non-host home waiting screen.

use super::model::{
    JoinScreen, button, loading, own_ready, privacy_button, problem, room_header, seat_header,
    showcase, table_cards,
};
use super::taps::SeatTap;
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::shell::{ButtonKind, EmptyState, Pill, PillTone};
use crate::seat::SeatMachine;
use crate::seat::wire::{HostChoice, HostStep, LobbyStep, SeatCard, SeatView, StoryState};

/// What the TV's home screen shows now, for the seat the view is of: the host's menu, one button
/// for each choice in the TV menu's order (and the host's settings once Settings was chosen), or
/// for another seat the line that says who chooses. Drawn only from the seat's view.
pub(super) fn home_screen(machine: &SeatMachine, seat: &SeatCard, view: &SeatView) -> JoinScreen {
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
pub(super) fn host_chooser(
    machine: &SeatMachine,
    seat: &SeatCard,
    view: &SeatView,
) -> Option<JoinScreen> {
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
