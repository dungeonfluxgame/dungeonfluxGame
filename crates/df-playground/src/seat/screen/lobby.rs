//! Seated lobby waiting screen, end-of-run chronicle decision, and public hero profile inspector.

use super::host::{home_screen, host_chooser};
use super::model::{
    JoinScreen, Showcase, build_line, button, loading, own_ready, privacy_button, problem,
    room_header, seat_header, showcase, table_cards,
};
use super::taps::{LobbyTap, SeatTap};
use crate::phone_kit::page::{Block, Row, Stat};
use crate::phone_kit::shell::{ButtonKind, Pill, PillTone};
use crate::seat::SeatMachine;
use crate::seat::wire::{
    DayEnd, HostChoice, LobbyStep, SeatCard, SeatHeroProfile, SeatView, StoryState, TablePlayer,
    TableStage, TvScreen,
};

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

pub(super) fn seated(
    machine: &SeatMachine,
    seat: &SeatCard,
    view: Option<&SeatView>,
) -> Option<JoinScreen> {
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
    if seat.hero.is_some() {
        body_buttons.push(button(
            "Inspect / Edit Hero",
            ButtonKind::Secondary,
            SeatTap::EditHero,
        ));
    }
    if view.can_toggle_ready {
        if own_ready(view) {
            buttons.push(button(
                "Cancel Ready",
                ButtonKind::Secondary,
                SeatTap::Act(LobbyStep::Unready),
            ));
        } else {
            buttons.push(button(
                "I'm ready",
                ButtonKind::Primary,
                SeatTap::Act(LobbyStep::Ready),
            ));
        }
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
            failed
                .or_else(|| {
                    view.session_pool
                        .as_ref()
                        .filter(|pool| pool.enforced && pool.balance_micro_usd == 0)
                        .map(|_| Pill {
                            text: "Session credit is empty — tap Options → Add credits before \
                                   starting."
                                .to_owned(),
                            tone: PillTone::Warn,
                            glyph: None,
                        })
                })
                .or_else(|| {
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
