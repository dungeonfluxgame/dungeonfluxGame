//! The seat dev routes that manage the players books, the asks and the notes: loopback listener
//! only, so the production host is built without them (`dev-surfaces`).

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::{get, post};

use df_playground::seat::wire::{HostChoice, SeatIntentReply};
use df_table::lobby::LobbyAction;

use super::{checked_name, leave, now_ms, path, record_seated};
use crate::dev_http::{read_body, reply};
use crate::limits::LONGEST_INBOX_WAIT;
use crate::seat::HostTake;
use crate::seat::book::{Book, Holder};
use crate::seat::request::{
    AdventureStarted, ApprovalAnswer, Approved, AskClear, AskSet, Asked, FriendAdd, FriendRemove,
    HeroAdd, HeroAdded, HostPromote, HostPromoted, Inbox, InboxWait, PersonaBind, PlayersReport,
    SeatError, SeatNote, SeatRemove, SeatsNamed, StartAdventure, StartAdventureMode,
};
use crate::seat::scenario;
use crate::seat::table;
use crate::seat::talk::{Asking, InboxEntry};
use crate::state::AppState;

/// `POST path::PERSONA`: the character the hero at a seat plays, or none.
async fn bind_persona(
    State(state): State<Arc<AppState>>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let PersonaBind { seat, persona } = read_body(bytes)?;
        if let Some(persona) = &persona {
            crate::persona::generate::load_persona(&state, persona)
                .await
                .map_err(|_| SeatError::UnknownPersona {
                    persona: persona.clone(),
                })?;
        }
        let mut open = state.seats().open().await?;
        open.books().bind_persona(seat, persona.as_deref())?;
        open.save(Book::Seats).await?;
        state.record_line(format!(
            "SEAT persona seat={seat} persona={}",
            persona.as_deref().unwrap_or("-")
        ));
        Ok::<_, SeatError>(open.books().report(
            state.seats().room_code(),
            crate::seat::room::host_link(&state),
        ))
    }
    .await;
    reply(result)
}

/// `POST path::ASK`: what the table asks a seat now, replacing what it was asked.
/// That a runner's seat call (`ask`, `inbox`, `note`) about `seats` is the current day's: its run
/// token (`DEV_RUN_HEADER`) is the running day's, or it sends none and none of `seats` plays a day
/// (a developer's own call). A runner an earlier host left behind is refused `not_this_run`, with
/// one `SCENARIO stale_runner route= token= seats=` line.
async fn check_run(
    state: &AppState,
    headers: &HeaderMap,
    route: &str,
    seats: &[u64],
) -> Result<(), SeatError> {
    let sent = headers
        .get(crate::seat::key::DEV_RUN_HEADER)
        .and_then(|value| value.to_str().ok());
    let running = match state.seats().scenario() {
        Some(scenario) => scenario.run().await,
        None => None,
    };
    let current = match (sent, &running) {
        (Some(sent), Some((token, _))) => {
            crate::seat::room::constant_time_eq(sent.as_bytes(), token.as_bytes())
        }
        (Some(_), None) => false,
        (None, Some((_, party))) => !seats.iter().any(|seat| party.contains(seat)),
        (None, None) => true,
    };
    if current {
        return Ok(());
    }
    state.record_line_and_echo(format!(
        "SCENARIO stale_runner route={route} token={} seats={}",
        sent.map_or("-", super::scenario::token_prefix),
        scenario::seats_text(seats.iter().copied())
    ));
    Err(SeatError::NotThisRun)
}

async fn set_ask(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let AskSet {
            to,
            kind,
            prompt,
            cards,
            note,
        } = read_body(bytes)?;
        let seats = seats_named(&state, &to).await?;
        check_run(&state, &headers, "ask", &seats).await?;
        let card_count = cards.len();
        let ask = state.seats().talk().ask(
            &seats,
            Asking {
                kind,
                prompt,
                cards,
                note,
            },
        );
        let indicator_label = if seats.len() == 1 {
            let hero = state
                .seats()
                .open()
                .await
                .ok()
                .map(|mut open| super::seat_hero_name(open.books(), seats[0]));
            hero.map_or_else(
                || "Waiting for player action".to_owned(),
                |name| format!("{name}'s turn — Waiting for action"),
            )
        } else {
            "Waiting for party action".to_owned()
        };
        super::show_player_action_indicator(
            &state,
            Some((indicator_label, df_playground::overlay::Glyph::Sword)),
        )
        .await;
        state.record_line(format!(
            "SEAT asked seat={} ask={ask} kind={} cards={card_count} party={}",
            scenario::seats_text(seats.iter().copied()),
            kind.key(),
            seats.len() > 1
        ));
        Ok::<_, SeatError>(Asked { ask, seats })
    }
    .await;
    reply(result)
}

/// `POST path::ASK_CLEAR`: the table stops asking a seat.
async fn clear_ask(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let AskClear { to } = read_body(bytes)?;
        let seats = seats_named(&state, &to).await?;
        check_run(&state, &headers, "ask_clear", &seats).await?;
        for seat in seats {
            if state.seats().talk().clear_ask(seat) {
                state.record_line(format!("SEAT ask_cleared seat={seat}"));
            }
        }
        Ok::<_, SeatError>(Inbox::Empty)
    }
    .await;
    reply(result)
}

/// `POST path::NOTE`: a word from the table for a seat, shown on its phone until the next ask. The
/// words are never logged, only their length.
async fn note(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let SeatNote { seat, text } = read_body(bytes)?;
        check_run(&state, &headers, "note", &[seat]).await?;
        let text = text.trim();
        if text.is_empty() {
            return Err(SeatError::EmptyLine);
        }
        state.seats().talk().note(seat, text);
        state.record_line(format!(
            "SEAT noted seat={seat} chars={}",
            text.chars().count()
        ));
        Ok::<_, SeatError>(Inbox::Empty)
    }
    .await;
    reply(result)
}

/// `POST path::INBOX`: the next line a seat says, waiting for it up to the asked time (at most
/// `LONGEST_INBOX_WAIT`).
async fn inbox(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let InboxWait { from, wait_ms } = read_body(bytes)?;
        // Who left the game since the last look reaches the runner as `Left` (`presence`).
        crate::seat::presence::sweep(&state, now_ms()).await?;
        let patience = Duration::from_millis(wait_ms).min(LONGEST_INBOX_WAIT);
        // A seat named is waited on as named, held or not; the party is the day's seats.
        let seats = match &from {
            SeatsNamed::Seats(seats) => seats.clone(),
            SeatsNamed::Party => seats_named(&state, &from).await?,
        };
        check_run(&state, &headers, "inbox", &seats).await?;
        Ok::<_, SeatError>(match state.seats().next_line(&seats, patience).await {
            Some((seat, InboxEntry::Line(line))) => Inbox::Said {
                seat,
                ask: line.ask,
                kind: line.kind,
                thing: line.thing,
                text: line.text,
                to: line.to,
                at_ms: line.at_ms,
            },
            Some((seat, InboxEntry::Cast { note, at_ms })) => Inbox::Cast {
                seat,
                spell: note.spell,
                name: note.name,
                level: note.level,
                ritual: note.ritual,
                summary: note.summary,
                casting_time: note.casting_time,
                ability: note.ability,
                restriction: note.restriction,
                at_ms,
            },
            Some((seat, InboxEntry::Left { at_ms })) => Inbox::Left { seat, at_ms },
            None => Inbox::Empty,
        })
    }
    .await;
    reply(result)
}

/// The seats `named` names, each once, in the order given: the seats named, each held in the book
/// (`unknown_seat` otherwise); or the party, the seats of the day running now, else every seat that
/// plays a character, in seat order (`no_party` when there is none).
async fn seats_named(state: &AppState, named: &SeatsNamed) -> Result<Vec<u64>, SeatError> {
    let mut open = state.seats().open().await?;
    let books = open.books();
    let seats = match named {
        SeatsNamed::Seats(seats) => {
            let mut unique: Vec<u64> = Vec::with_capacity(seats.len());
            for seat in seats {
                if books.record_at(*seat).is_none() {
                    return Err(SeatError::UnknownSeat { seat: *seat });
                }
                if !unique.contains(seat) {
                    unique.push(*seat);
                }
            }
            unique
        }
        SeatsNamed::Party => {
            let running = match state.seats().scenario() {
                Some(scenario) => scenario.party().await,
                None => Vec::new(),
            };
            if running.is_empty() {
                let mut playing: Vec<u64> = books
                    .records()
                    .iter()
                    .filter(|record| record.persona.is_some())
                    .map(|record| record.seat)
                    .collect();
                playing.sort_unstable();
                playing
            } else {
                running
            }
        }
    };
    if seats.is_empty() {
        return Err(SeatError::NoParty);
    }
    Ok(seats)
}

/// `GET path::PLAYERS`.
async fn players(State(state): State<Arc<AppState>>) -> Response {
    let result = async {
        Ok::<PlayersReport, SeatError>(state.seats().open().await?.books().report(
            state.seats().room_code(),
            crate::seat::room::host_link(&state),
        ))
    }
    .await;
    reply(result)
}

/// `POST path::FRIEND_ADD`.
async fn friend_add(
    State(state): State<Arc<AppState>>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let FriendAdd { name } = read_body(bytes)?;
        let mut open = state.seats().open().await?;
        let friend = open.books().add_friend(checked_name(&name)?)?;
        open.save(Book::Friends).await?;
        state.record_line(format!("SEAT friend_added profile={}", friend.id));
        Ok::<_, SeatError>(friend)
    }
    .await;
    reply(result)
}

/// `POST path::FRIEND_REMOVE`.
async fn friend_remove(
    State(state): State<Arc<AppState>>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let FriendRemove { profile } = read_body(bytes)?;
        let mut open = state.seats().open().await?;
        open.books().remove_friend(profile)?;
        open.save(Book::Friends).await?;
        state.record_line(format!("SEAT friend_removed profile={profile}"));
        Ok::<_, SeatError>(open.books().report(
            state.seats().room_code(),
            crate::seat::room::host_link(&state),
        ))
    }
    .await;
    reply(result)
}

/// `POST path::APPROVE`: the friend takes the seat their profile holds (handed over from another
/// phone), the seat this key holds, or the first free one.
async fn approve(
    State(state): State<Arc<AppState>>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let ApprovalAnswer { request } = read_body(bytes)?;
        let mut open = state.seats().open().await?;
        let engine = state.engine()?;
        let books = open.books();
        let pending = books.waiting(request)?.clone();
        let name = books
            .friend(pending.profile)
            .ok_or(SeatError::UnknownFriend {
                profile: pending.profile,
            })?
            .name
            .clone();
        let own = books.seat_of(&pending.key).map(|record| record.seat);
        let held = books.profile_seat(pending.profile).or(own);
        let free = books.free_seats();
        let seat = match held {
            Some(seat) => {
                table::sit_down(engine, seat).await?;
                seat
            }
            None => table::take_free_seat(engine, &free).await?,
        };
        // The phone moves to the friend's seat: the seat it held leaves the table, and a seat
        // that changes hands forgets what it was asked.
        if let Some(old) = own.filter(|old| *old != seat) {
            let view = table::quiet_view(engine, old).await?;
            if table::is_seated(&view) {
                table::act(engine, old, LobbyAction::Leave).await?;
            }
            state.seats().talk().forget_seat(old);
            state.record_line(format!("SEAT left seat={old} moved_to={seat}"));
        }
        if own != Some(seat) {
            state.seats().talk().forget_seat(seat);
        }
        let books = open.books();
        books.take_waiting(request)?;
        let holder = Holder::Friend {
            profile: pending.profile,
        };
        let card = books.seat(&pending.key, seat, holder, &name, now_ms());
        open.save(Book::Seats).await?;
        state.record_line(format!("SEAT approved request={request} seat={seat}"));
        record_seated(&state, &card);
        Ok::<_, SeatError>(Approved { seat: card })
    }
    .await;
    reply(result)
}

/// `POST path::REFUSE`.
async fn refuse(
    State(state): State<Arc<AppState>>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let ApprovalAnswer { request } = read_body(bytes)?;
        let mut open = state.seats().open().await?;
        open.books().refuse(request)?;
        state.record_line(format!(
            "SEAT refused reason=refused_by_host request={request}"
        ));
        Ok::<_, SeatError>(open.books().report(
            state.seats().room_code(),
            crate::seat::room::host_link(&state),
        ))
    }
    .await;
    reply(result)
}

/// `POST path::HERO_ADD`.
async fn hero_add(
    State(state): State<Arc<AppState>>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let HeroAdd {
            seat,
            name,
            species,
            class,
        } = read_body(bytes)?;
        let mut open = state.seats().open().await?;
        let hero = open.books().add_hero(
            seat,
            checked_name(&name)?,
            checked_name(&species)?,
            checked_name(&class)?,
        )?;
        open.save(Book::Heroes).await?;
        state.record_line(format!("SEAT hero_added seat={seat} hero={}", hero.id));
        Ok::<_, SeatError>(HeroAdded { hero })
    }
    .await;
    reply(result)
}

/// `POST path::SEAT_REMOVE`.
async fn seat_remove(
    State(state): State<Arc<AppState>>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let SeatRemove { seat } = read_body(bytes)?;
        let known = state
            .seats()
            .open()
            .await?
            .books()
            .record_at(seat)
            .is_some();
        if !known {
            return Err(SeatError::UnknownSeat { seat });
        }
        match leave(&state, None, seat).await? {
            SeatIntentReply::Applied | SeatIntentReply::Left => {}
            SeatIntentReply::Declined { .. } => {
                // Active play declined a lobby Leave: still mark the seat left in play and clear
                // any lingering open ask so a removed seat can never show as "Waiting for <hero>".
                let _ = crate::seat::presence::leave_play(&state, seat, now_ms()).await;
                state.seats().talk().forget_seat(seat);
                state.battle_session().remove_seat(seat);
                state.announce_change();
            }
        }
        Ok::<_, SeatError>(state.seats().open().await?.books().report(
            state.seats().room_code(),
            crate::seat::room::host_link(&state),
        ))
    }
    .await;
    reply(result)
}

/// `POST path::SAVE`: checkpoints the runner's flow state and writes the active story's full
/// durable save file atomically.
async fn save_checkpoint(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        check_run(&state, &headers, "save", &[]).await?;
        let runner: crate::seat::saves::RunnerResumeState = read_body(bytes)?;
        state.seats().set_runner_state(Some(runner.clone()));
        let active_id = state.seats().active_save_id().unwrap_or_else(|| {
            let id = crate::seat::saves::new_save_id(now_ms());
            state.seats().set_active_save_id(Some(id.clone()));
            id
        });
        let heroes = match state.seats().scenario() {
            Some(scenario) => scenario.running_heroes().await,
            None => Vec::new(),
        };
        let saved =
            crate::seat::saves::capture_live(&state, active_id, heroes, runner, false).await?;
        Ok::<_, SeatError>(saved.summary())
    }
    .await;
    reply(result)
}

/// One saved adventure with its available dev rewind points (`GET path::SAVES`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct SavedEntryReport {
    pub(crate) summary: df_playground::seat::wire::SavedAdventureSummary,
    pub(crate) rewind_points: Vec<crate::seat::saves::RewindPoint>,
}

/// Request body for `POST path::REWIND`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RewindRequest {
    pub(crate) id: String,
    pub(crate) target: crate::seat::saves::RewindTarget,
}

/// `GET path::SAVES`: lists all saved adventures and their per-turn rewind points.
async fn list_saves(State(state): State<Arc<AppState>>) -> Response {
    let dir = crate::seat::saves::saves_directory(&state);
    let result = crate::blocking::run_blocking(
        move || {
            let summaries = crate::seat::saves::list_summaries(&dir);
            let entries: Vec<SavedEntryReport> = summaries
                .into_iter()
                .map(|summary| {
                    let rewind_points = crate::seat::saves::list_rewind_points(&dir, &summary.id)
                        .unwrap_or_default();
                    SavedEntryReport {
                        summary,
                        rewind_points,
                    }
                })
                .collect();
            Ok::<_, SeatError>(entries)
        },
        SeatError::Storage {
            cause: crate::io_cause::IoCause::Other,
        },
    )
    .await;
    reply(result)
}

/// `POST path::REWIND`: rewinds a saved adventure back to an earlier turn snapshot (stopping any
/// running scenario cleanly first so the party can immediately continue from the rewound turn).
async fn rewind_adventure(
    State(state): State<Arc<AppState>>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let RewindRequest { id, target } = read_body(bytes)?;
        // If a scenario is currently running, pause/stop it cleanly before rewinding.
        if let Some(scenario) = state.seats().scenario()
            && !scenario.party().await.is_empty()
        {
            let _ = crate::seat::scenario::pause_save(&state, scenario).await;
        }
        let dir = crate::seat::saves::saves_directory(&state);
        let save_id = id.clone();
        let rewound = crate::blocking::run_blocking(
            move || crate::seat::saves::rewind_save(&dir, &save_id, target),
            SeatError::Storage {
                cause: crate::io_cause::IoCause::Other,
            },
        )
        .await?;
        state.record_line_and_echo(format!(
            "SEAT adventure_rewound id={} step={} scene={}/{} place={} clues={} lines={}",
            rewound.id,
            rewound.runner.step,
            rewound.scene_index,
            rewound.scene_count,
            rewound.place_id,
            rewound.clues_found,
            rewound.transcript.len()
        ));
        Ok::<_, SeatError>(rewound.summary())
    }
    .await;
    reply(result)
}

/// `POST path::SEED_STARTERS`: idempotently seeds 6 ready-to-pick shared starter heroes
/// (`HeroOwner::Shared`) so up to 6 real playtesters can join and start immediately.
async fn seed_starters(State(state): State<Arc<AppState>>) -> Response {
    const STARTERS: [(&str, &str, &str, &[&str]); 6] = [
        (
            "Brannoch",
            "human",
            "fighter",
            &["portrait-11.png", "look-5-v1.png"],
        ),
        (
            "Lyra",
            "elf",
            "cleric",
            &["portrait-12.png", "look-1-v1.png"],
        ),
        ("Vex", "halfling", "rogue", &["look-1-v4.png"]),
        ("Orion", "elf", "wizard", &["look-1-v1.png"]),
        ("Kaelen", "human", "ranger", &["look-2-v1.png"]),
        (
            "Wren",
            "dwarf",
            "paladin",
            &["look-1-v3.png", "look-3-v5.png"],
        ),
    ];
    let result = async {
        let media_dir = crate::media_library::media_directory(state.playground().files());
        let mut open = state.seats().open().await?;
        let mut seeded = Vec::with_capacity(STARTERS.len());
        for (name, species, class, candidates) in STARTERS {
            let portrait = candidates
                .iter()
                .find(|file| media_dir.join(file).is_file())
                .map(|file| (*file).to_owned());
            let card = open.books().add_shared_starter(
                name,
                species,
                class,
                portrait.clone(),
                portrait.clone(),
                portrait,
            )?;
            seeded.push(card);
        }
        open.save(Book::Heroes).await?;
        drop(open);
        for card in &seeded {
            let hero_start = df_table::creation::HeroStart {
                hero: card.id,
                name: card.name.clone(),
                species: card.species.clone(),
                class: card.class.clone(),
                portrait: card.portrait.clone(),
                public_story: Vec::new(),
            };
            if let Err(error) = crate::creation::seed_starter_build(&state, hero_start).await {
                state.record_line_and_echo(format!(
                    "SEAT starter_build_warning hero={} error={error:?}",
                    card.id
                ));
            }
        }
        state.record_line_and_echo(format!("SEAT starters_seeded count={}", seeded.len()));
        Ok::<_, SeatError>(seeded)
    }
    .await;
    reply(result)
}

/// `POST path::HOST`: promotes a seated player to host (default `force = true` so operators can
/// reassign host cleanly), refreshes lobby/seat views, and logs `SEAT host promoted`.
async fn promote_host(
    State(state): State<Arc<AppState>>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let HostPromote { seat, force } = read_body(bytes)?;
        let force = force.unwrap_or(true);
        let previous_host = if force {
            state.seats().force_claim_host(seat).await?
        } else {
            let known = state
                .seats()
                .open()
                .await?
                .books()
                .record_at(seat)
                .is_some();
            if !known {
                return Err(SeatError::UnknownSeat { seat });
            }
            let previous = state.seats().host_seat();
            match state.seats().claim_host(seat).await? {
                HostTake::Taken => return Err(SeatError::HostTaken),
                HostTake::Claimed | HostTake::Already => previous,
            }
        };
        let _ = crate::seat::lobby::show(&state).await;
        state.announce_change();
        state.record_line(format!("SEAT host promoted seat={seat} source=dev"));
        Ok::<_, SeatError>(HostPromoted {
            seat,
            previous_host,
        })
    }
    .await;
    reply(result)
}

/// `POST path::START_ADVENTURE`: starts a new adventure (`free_roam` or `story`, defaulting to
/// `free_roam`) through the exact same `host_choice` path as host `NewAdventure` / `FreeRoam` /
/// `Story`.
async fn start_adventure(
    State(state): State<Arc<AppState>>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let StartAdventure { mode } = read_body(bytes)?;
        let seat = state.seats().host_seat().ok_or(SeatError::NotHost)?;
        super::host_choice(&state, seat, HostChoice::NewAdventure, None).await?;
        let choice = match mode {
            StartAdventureMode::FreeRoam => HostChoice::FreeRoam,
            StartAdventureMode::Story => HostChoice::Story,
        };
        super::host_choice(&state, seat, choice, None).await?;
        state.announce_change();
        Ok::<_, SeatError>(AdventureStarted { seat, mode })
    }
    .await;
    reply(result)
}

/// The dev routes that manage the players books, for the loopback listener only.
pub(crate) fn dev_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(path::PLAYERS, get(players))
        .route(path::FRIEND_ADD, post(friend_add))
        .route(path::FRIEND_REMOVE, post(friend_remove))
        .route(path::APPROVE, post(approve))
        .route(path::REFUSE, post(refuse))
        .route(path::HERO_ADD, post(hero_add))
        .route(path::SEAT_REMOVE, post(seat_remove))
        .route(path::SEED_STARTERS, post(seed_starters))
        .route(path::HOST, post(promote_host))
        .route(path::START_ADVENTURE, post(start_adventure))
        .route(path::PERSONA, post(bind_persona))
        .route(path::ASK, post(set_ask))
        .route(path::ASK_CLEAR, post(clear_ask))
        .route(path::NOTE, post(note))
        .route(path::INBOX, post(inbox))
        .route(path::SAVE, post(save_checkpoint))
        .route(path::SAVES, get(list_saves))
        .route(path::REWIND, post(rewind_adventure))
        .with_state(state)
}
