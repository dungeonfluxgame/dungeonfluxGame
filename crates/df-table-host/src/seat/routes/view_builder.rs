//! Seat view construction (`GET PLAY_SEAT_VIEW` and `PlaygroundService.WatchSeat`),
//! audience-safe lobby hero profiles, speaker/hero display-name resolution, story projection,
//! and voice-input state.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;

use df_playground::overlay::Edit;
use df_playground::seat::wire::{
    AnsweredBy, SeatHeroAbility, SeatHeroProfile, SeatStory, SeatStt, SeatView, SessionPoolSummary,
    StoryLine, TableHero, TablePlayer, TableStage,
};
use df_table::lobby::LobbyAction;

use super::helpers::{gated, now_ms};
use super::saves_routes::{ensure_checkpoint_saved_for_continue, list_save_summaries};
use crate::blocking::run_blocking;
use crate::dev_http::reply;
use crate::engine::request::AudienceSpec;
use crate::seat::book::{Book, Books, SeatRecord};
use crate::seat::key::{KeyHash, SeatCaller};
use crate::seat::request::SeatError;
use crate::seat::table;
use crate::state::AppState;

/// Fallback speaker label when a heard line has a blank or unresolvable internal speaker id.
const UNKNOWN_SPEAKER: &str = "Someone";

/// Everyone the book seats, with whether the table has them now (a player who has not come back
/// since a restart is away) and whether they are ready, read from each seat's own view.
pub(crate) async fn table_players(
    state: &AppState,
    records: &[SeatRecord],
    own: Option<&KeyHash>,
) -> Result<Vec<TablePlayer>, SeatError> {
    let heroes = table_heroes(state, records).await?;
    table_players_with_heroes(state, records, heroes, own).await
}

async fn table_players_with_heroes(
    state: &AppState,
    records: &[SeatRecord],
    heroes: Vec<Option<TableHero>>,
    own: Option<&KeyHash>,
) -> Result<Vec<TablePlayer>, SeatError> {
    let engine = state.engine()?;
    // Batch per-seat authoritative engine queries concurrently instead of awaiting sequentially.
    let views = futures_util::future::try_join_all(
        records
            .iter()
            .map(|record| table::authoritative(engine, record.seat)),
    )
    .await?;
    let mut players = Vec::with_capacity(records.len());
    for ((record, hero), view) in records.iter().zip(heroes).zip(views) {
        // The roster is the table's own state: a seat that is held or revoked is still at the
        // table and ready or not, and only its own delivery is withheld.
        players.push(TablePlayer {
            seat: record.seat,
            name: record.name.clone(),
            present: table::is_seated(&view) && !state.seats().presence().has_left(record.seat),
            ready: table::is_ready(&view),
            you: own == Some(&record.key),
            hero,
        });
    }
    Ok(players)
}

fn heroes_from_books(
    books: &Books,
    records: &[SeatRecord],
    locked_only_for_others: Option<u64>,
) -> Vec<Option<TableHero>> {
    records
        .iter()
        .map(|record| {
            let hero = books.hero(record.hero?)?;
            if let Some(caller_seat) = locked_only_for_others
                && record.seat != caller_seat
                && !hero.locked
            {
                return None;
            }
            Some(TableHero {
                id: hero.id,
                name: hero.name.clone(),
                species: hero.species.clone(),
                class: hero.class.clone(),
                portrait: hero.portrait.clone(),
                pack: hero.pack.clone(),
            })
        })
        .collect()
}

/// Audience-safe facts read under the seat book lock to build each seated hero's public lobby
/// profile without exposing private account IDs, keys, or host notes.
struct HeroProfileSeed {
    seat: u64,
    hero_id: u64,
    name: String,
    species: String,
    class: String,
    portrait: Option<String>,
    backstory: df_playground::pages::creation::HeroBackstory,
    base_picks: BTreeMap<String, String>,
    carry_over_items: Vec<df_playground::seat::wire::CarriedItem>,
}

pub(crate) fn title_slug(id: &str) -> String {
    id.split(|ch: char| ch == '-' || ch == '_' || ch.is_whitespace())
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn trimmed_option(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn profile_seeds_from_books(
    books: &Books,
    records: &[SeatRecord],
    caller_seat: u64,
) -> Vec<HeroProfileSeed> {
    records
        .iter()
        .filter_map(|record| {
            let hero = books.hero(record.hero?)?;
            if record.seat != caller_seat && !hero.locked {
                return None;
            }
            let portrait = hero
                .pack
                .ready
                .picture()
                .or_else(|| hero.pack.portrait.picture())
                .or(hero.portrait.as_deref())
                .or_else(|| hero.pack.headshot.picture())
                .map(str::to_owned);
            Some(HeroProfileSeed {
                seat: record.seat,
                hero_id: hero.id,
                name: hero.name.clone(),
                species: hero.species.clone(),
                class: hero.class.clone(),
                portrait,
                backstory: hero.backstory.clone(),
                base_picks: hero.base_picks.clone(),
                carry_over_items: hero.carry_over.items.clone(),
            })
        })
        .collect()
}

fn build_hero_profile(
    seed: HeroProfileSeed,
    sheet: Option<df_playground::pages::wire::HeroSheetView>,
) -> SeatHeroProfile {
    let mut equipment = sheet
        .as_ref()
        .map(|sheet| sheet.equipment.clone())
        .unwrap_or_default();
    for item in seed.carry_over_items {
        let label = if item.qty > 1 {
            format!("{} ×{}", item.name, item.qty)
        } else {
            item.name
        };
        if !equipment.iter().any(|existing| existing == &label) {
            equipment.push(label);
        }
    }
    let skills = sheet
        .as_ref()
        .map(|sheet| {
            sheet
                .skills
                .iter()
                .filter(|skill| skill.source.is_some() || skill.expertise)
                .map(|skill| {
                    let suffix = if skill.expertise { " (Expertise)" } else { "" };
                    format!("{} {:+}{suffix}", skill.name, skill.bonus)
                })
                .collect()
        })
        .unwrap_or_default();
    let ability_scores = sheet
        .as_ref()
        .map(|sheet| {
            sheet
                .abilities
                .iter()
                .map(|ability| SeatHeroAbility {
                    key: ability.key.to_uppercase(),
                    score: ability.score,
                    modifier: ability.modifier,
                })
                .collect()
        })
        .unwrap_or_default();
    SeatHeroProfile {
        seat: seed.seat,
        hero_id: seed.hero_id,
        name: seed.name,
        species: sheet
            .as_ref()
            .and_then(|sheet| trimmed_option(&sheet.species))
            .unwrap_or_else(|| title_slug(&seed.species)),
        class: sheet
            .as_ref()
            .and_then(|sheet| trimmed_option(&sheet.class))
            .unwrap_or_else(|| title_slug(&seed.class)),
        level: sheet.as_ref().map_or(1, |sheet| sheet.level),
        portrait: seed.portrait,
        max_hp: sheet.as_ref().map(|sheet| sheet.hit_points),
        armor_class: sheet.as_ref().map(|sheet| sheet.armor_class),
        armor_note: sheet
            .as_ref()
            .and_then(|sheet| trimmed_option(&sheet.armor_note)),
        initiative: sheet.as_ref().map(|sheet| sheet.initiative),
        speed_feet: sheet.as_ref().and_then(|sheet| sheet.speed_feet),
        ability_scores,
        background: sheet
            .as_ref()
            .and_then(|sheet| trimmed_option(&sheet.background)),
        origin_feats: sheet
            .as_ref()
            .map(|sheet| sheet.feats.clone())
            .unwrap_or_default(),
        outlook: sheet
            .as_ref()
            .and_then(|sheet| trimmed_option(&sheet.alignment)),
        skills,
        languages: sheet
            .as_ref()
            .map(|sheet| sheet.languages.clone())
            .unwrap_or_default(),
        equipment,
        backstory_summary: trimmed_option(&seed.backstory.quick),
        backstory_detail: trimmed_option(&seed.backstory.details),
    }
}

/// Builds audience-safe public hero profiles for every seated hero while the lobby gathers,
/// reading `creation.json` once on a blocking thread for all seats and falling back to saved
/// `base_picks` for locked or imported heroes.
async fn party_profiles(state: &AppState, seeds: Vec<HeroProfileSeed>) -> Vec<SeatHeroProfile> {
    if seeds.is_empty() {
        return Vec::new();
    }
    let creation_path = state.players_dir().join("creation.json");
    run_blocking(
        move || {
            let table: Option<df_table::creation::CreationTable> = std::fs::read(&creation_path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok());
            Ok::<_, ()>(
                seeds
                    .into_iter()
                    .map(|seed| {
                        let sheet = table
                            .as_ref()
                            .and_then(|table| table.build_of(seed.hero_id))
                            .and_then(|build| {
                                crate::creation::HeroRules::sheet(
                                    build.hero.as_ref()?,
                                    &build.draft,
                                )
                                .ok()
                            })
                            .map(|derived| crate::creation::sheet_view(&derived))
                            .or_else(|| {
                                (!seed.base_picks.is_empty())
                                    .then(|| {
                                        df_rules::hero::derive_hero(
                                            &format!("hero-{}", seed.hero_id),
                                            &seed.name,
                                            &seed.base_picks,
                                        )
                                        .ok()
                                        .map(|derived| crate::creation::sheet_view(&derived))
                                    })
                                    .flatten()
                            });
                        build_hero_profile(seed, sheet)
                    })
                    .collect(),
            )
        },
        (),
    )
    .await
    .unwrap_or_default()
}

/// The hero each of `records` plays, from the hero library, with its pack.
async fn table_heroes(
    state: &AppState,
    records: &[SeatRecord],
) -> Result<Vec<Option<TableHero>>, SeatError> {
    let mut open = state.seats().open().await?;
    Ok(heroes_from_books(open.books(), records, None))
}

/// `GET PLAY_SEAT_VIEW`: the seat's view (one `ENGINE wire_view` line) as typed data, and who is
/// at the table.
pub(super) async fn seat_view(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    reply(build_seat_view(&state, &headers).await)
}

/// Shared seat-view builder used by both `GET /play/seat/view` and `PlaygroundService.WatchSeat`.
pub(crate) async fn build_seat_view(
    state: &Arc<AppState>,
    headers: &HeaderMap,
) -> Result<SeatView, SeatError> {
    let SeatCaller { record } = SeatCaller::of(state, headers).await?;
    let (seat, holder) = (record.seat, record.key.clone());
    let built = async {
        let (key, persona) = (record.key, record.persona);
        // Who went away or came back shows on every phone's next look (`presence`).
        crate::seat::presence::sweep(state, now_ms()).await?;
        // The TV lobby follows the table while it gathers.
        crate::seat::lobby::show(state).await;
        // Read talk state before locking `SeatDesk::books` so all book reads batch into one lock.
        let ask = state.seats().talk().ask_of(seat).cloned();
        let asked_seat = state.seats().talk().single_asked_seat();
        let resolving_action = ask.is_none() && state.seats().talk().is_resolving(seat);
        let answered = state.seats().talk().answered_of(seat).cloned();
        let (records, heroes, profile_seeds, active_hero, answered_by) = {
            let mut open = state.seats().open().await?;
            let books = open.books();
            let records = books.records().to_vec();
            let heroes = heroes_from_books(books, &records, Some(seat));
            let profile_seeds = profile_seeds_from_books(books, &records, seat);
            let active_hero = if ask.is_none() && !resolving_action {
                match asked_seat {
                    Some(other)
                        if other != seat
                            && books.record_at(other).is_some()
                            && !state.seats().presence().is_left(other) =>
                    {
                        Some(seat_hero_name(books, other))
                    }
                    _ => None,
                }
            } else {
                None
            };
            let answered_by = answered.map(|answered| AnsweredBy {
                ask: answered.ask,
                seat: answered.seat,
                hero: seat_hero_name(books, answered.seat),
                said: answered.said,
            });
            (records, heroes, profile_seeds, active_hero, answered_by)
        };
        let engine = state.engine()?;
        let (view, players) = tokio::try_join!(
            async {
                engine
                    .machine_view(AudienceSpec::Seat { seat })
                    .await
                    .map_err(SeatError::from)
            },
            table_players_with_heroes(state, &records, heroes, Some(&key)),
        )?;
        let gathering = table::is_gathering(&view);
        let party_profiles = if gathering {
            party_profiles(state, profile_seeds).await
        } else {
            Vec::new()
        };
        let mut host = state.seats().host_seat();
        if let Some(held) = host
            && !records.iter().any(|record| record.seat == held)
            && let Ok(mut open) = state.seats().open().await
        {
            if let Some(next_host) = state.seats().promote_fifo_host(open.books()) {
                let _ = open.save(Book::Seats).await;
                state.record_line(format!("SEAT host promoted seat={next_host} source=fifo"));
            }
            host = state.seats().host_seat();
        }
        let is_host = host == Some(seat);
        let host_name = host.and_then(|host| {
            records
                .iter()
                .find(|record| record.seat == host)
                .map(|record| record.name.clone())
        });
        // The play screen shows only once the table started; with a scenario, only while the
        // seat's day runs or after it ended (a binding left from an earlier host never shows).
        let playing = match state.seats().scenario() {
            Some(scenario) => scenario.playing(seat).await,
            None => persona,
        };
        let story = match playing.filter(|_| !table::is_gathering(&view)) {
            Some(persona) => Some(Box::new(story_of(state, seat, &persona).await)),
            None => None,
        };
        // Each read of the seat's talk is its own statement: the talk is locked while one runs.
        let talk_waiting = state.seats().talk().talk_waiting(seat);
        let notice = state.seats().talk().notice_of(seat);
        // The roll called for this seat's hero, and the card the shared screen showed for it:
        // the phone shows both as the screen does.
        let pending_roll = crate::persona::check::pending_roll(state, seat);
        if let Some(pending) = &pending_roll {
            state.seats().talk().roll_called(seat, &pending.roll_id);
        }
        let shown_roll = match state.playground().snapshot().scene.roll {
            Edit::Set(shown) => Some(shown.view),
            Edit::Keep | Edit::Clear => None,
        };
        let last_roll = state
            .seats()
            .talk()
            .last_roll(seat, shown_roll.as_ref())
            .map(Box::new);
        let stt = stt_of(state, seat);
        let (host_step, story_offers, story_state, story_draft) =
            crate::seat::adventure::view_of(state, is_host);
        Ok::<_, SeatError>(SeatView {
            revision: view
                .revision
                .as_ref()
                .and_then(|revision| revision.sequence)
                .unwrap_or_default(),
            stage: if table::is_gathering(&view) {
                TableStage::Gathering
            } else {
                TableStage::Playing
            },
            ready: table::is_ready(&view),
            can_toggle_ready: table::offers(&view, LobbyAction::Ready) || table::is_ready(&view),
            can_start: is_host
                && table::offers(&view, LobbyAction::Start)
                && !crate::seat::adventure::plotting(state)
                && crate::seat::adventure::story_stands(state),
            players,
            ask,
            active_hero,
            resolving_action,
            story,
            day_end: state
                .seats()
                .scenario()
                .and_then(|scenario| scenario.day_end(seat)),
            start_problem: state
                .seats()
                .scenario()
                .and_then(|scenario| scenario.start_problem(seat)),
            talk_waiting,
            stt,
            notice,
            pending_roll: pending_roll.map(Box::new),
            last_roll,
            answered_by,
            room_private: state.seats().room_private(),
            is_host,
            host_name,
            tv_screen: crate::seat::lobby::tv_screen_of(state, table::is_gathering(&view)),
            host_step,
            story_offers,
            story_state,
            story_draft,
            saved_adventures: if is_host {
                let mut summaries = list_save_summaries(state).await;
                if summaries.is_empty() && ensure_checkpoint_saved_for_continue(state).await {
                    summaries = list_save_summaries(state).await;
                }
                summaries
            } else {
                Vec::new()
            },
            active_battle: state.battle_session().battle_for_seat(seat),
            pending_chronicle: state
                .seats()
                .scenario()
                .and_then(|scenario| scenario.pending_chronicle(seat))
                .map(Box::new),
            session_pool: Some({
                let summary = state.spend().summary();
                SessionPoolSummary {
                    balance_micro_usd: summary.pool_balance_micro_usd,
                    total_contributed_micro_usd: summary.total_contributed_micro_usd,
                    total_billed_micro_usd: summary.total_billed_micro_usd,
                    profit_margin_bps: summary.profit_margin_bps,
                    enforced: summary.enforced,
                }
            }),
            party_profiles,
            visual_mode: state.narrative().visual_mode(),
        })
    }
    .await;
    gated(state, &holder, seat, built).await
}

/// The name of the hero `seat` plays, from the hero library; the player's name while it plays
/// none, and the seat's number when nobody holds it now.
pub(super) fn seat_hero_name(books: &mut Books, seat: u64) -> String {
    let Some(record) = books.record_at(seat).cloned() else {
        return format!("Seat {seat}");
    };
    record
        .hero
        .and_then(|hero| books.hero(hero))
        .map_or(record.name, |hero| hero.name.clone())
}

/// The name of the character `persona`: its persona's own name, else the name of the hero a seat
/// plays as it (before the day made the persona), never its id but as the last resort.
pub(crate) async fn hero_name(state: &Arc<AppState>, persona: &str) -> String {
    if let Ok(own) = crate::persona::generate::load_persona(state, persona).await {
        return own.display_name().to_owned();
    }
    let named = match state.seats().open().await {
        Ok(mut open) => {
            let books = open.books();
            books
                .records()
                .iter()
                .find(|record| record.persona.as_deref() == Some(persona))
                .and_then(|record| record.hero)
                .and_then(|hero| books.hero(hero))
                .map(|hero| hero.name.clone())
        }
        Err(_) => None,
    };
    named.unwrap_or_else(|| persona.to_owned())
}

/// The characters the seats play: the party, who know each other's names from the start.
pub(crate) async fn party_personas(state: &AppState) -> Vec<String> {
    match state.seats().open().await {
        Ok(mut open) => open
            .books()
            .records()
            .iter()
            .filter_map(|record| record.persona.clone())
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// The name the character `hero` knows the speaker of `line` by: their own name for their own
/// lines, a name they learned, else what the speaker does ("The innkeeper"); the narrator is "The
/// story". The one place a speaker's label is made (the phone's story and its notebook).
pub(crate) async fn speaker_name(state: &Arc<AppState>, hero: &str, line: &StoryLine) -> String {
    speaker_names(state, hero, std::slice::from_ref(line), None)
        .await
        .pop()
        .unwrap_or_else(|| UNKNOWN_SPEAKER.to_owned())
}

/// [`speaker_name`] of each of `lines`, in order, with the hero's state, stored personas, and
/// seated heroes read once for all of them. Pass `own_name` when the caller already resolved
/// `hero_name(state, hero)` so it is not loaded a second time.
async fn speaker_names(
    state: &Arc<AppState>,
    hero: &str,
    lines: &[StoryLine],
    own_name: Option<&str>,
) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for raw in lines
        .iter()
        .filter(|line| !line.you)
        .filter_map(|line| line.speaker.as_deref())
    {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !ids.iter().any(|existing| existing == trimmed) {
            ids.push(trimmed.to_owned());
        }
    }
    let has_speakers = !ids.is_empty();
    let (summaries, known, seated) = if has_speakers {
        let summaries = crate::persona::summaries_of(state, ids).await;
        let (party, seated) = seated_personas_and_names(state).await;
        // A state that cannot be read knows no names: the speakers are told by what they do.
        let (reader, hero_owned) = (Arc::clone(state), hero.to_owned());
        let known = run_blocking(
            move || {
                Ok::<_, ()>(crate::persona::known_names(
                    &crate::persona::load_state(&reader, &hero_owned),
                    &party,
                ))
            },
            (),
        )
        .await
        .unwrap_or_default();
        (summaries, known, seated)
    } else {
        (Vec::new(), Vec::new(), BTreeMap::new())
    };
    let own = if lines.iter().any(|line| line.you) {
        match own_name {
            Some(name) => Some(name.to_owned()),
            None => Some(hero_name(state, hero).await),
        }
    } else {
        None
    };
    lines
        .iter()
        .map(|line| {
            if line.you {
                return own.clone().unwrap_or_else(|| hero.to_owned());
            }
            let Some(raw) = line.speaker.as_deref() else {
                return "The story".to_owned();
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return UNKNOWN_SPEAKER.to_owned();
            }
            if let Some(summary) = summaries.iter().find(|summary| summary.id == trimmed) {
                return label_for(summary, &known);
            }
            if let Some(display) = seated.get(trimmed) {
                return display.clone();
            }
            if is_opaque_speaker_id(trimmed) {
                UNKNOWN_SPEAKER.to_owned()
            } else {
                trimmed.to_owned()
            }
        })
        .collect()
}

/// Collects seated party persona ids and maps seated characters' internal identifiers (`persona`,
/// `hero-<id>`, `seat-<n>`) and display names to their authoritative hero or seat display name in
/// one lock of the seat book.
async fn seated_personas_and_names(state: &AppState) -> (Vec<String>, BTreeMap<String, String>) {
    let mut party = Vec::new();
    let mut names = BTreeMap::new();
    let Ok(mut open) = state.seats().open().await else {
        return (party, names);
    };
    let books = open.books();
    for record in books.records() {
        if let Some(persona) = &record.persona {
            party.push(persona.clone());
        }
        let display = record
            .hero
            .and_then(|hero| books.hero(hero))
            .map(|hero| hero.name.trim())
            .filter(|name| !name.is_empty())
            .or_else(|| {
                let name = record.name.trim();
                (!name.is_empty()).then_some(name)
            });
        let Some(display) = display else {
            continue;
        };
        let display = display.to_owned();
        if let Some(persona) = &record.persona {
            names.insert(persona.clone(), display.clone());
        }
        if let Some(hero_id) = record.hero {
            names.insert(format!("hero-{hero_id}"), display.clone());
        }
        names.insert(format!("seat-{}", record.seat), display.clone());
        names.insert(display.clone(), display);
    }
    (party, names)
}

/// Whether an unmapped speaker string is an opaque internal identifier (`hero-2`, `seat-1`,
/// `mara_fenwick`, `old-town-smith`) rather than a human display name (`Kaelen`, `Bob Marley`,
/// `Mara Fenwick`).
fn is_opaque_speaker_id(speaker: &str) -> bool {
    let trimmed = speaker.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(char::is_control)
        || !trimmed.chars().any(char::is_alphabetic)
    {
        return true;
    }
    if is_indexed_internal_id(trimmed) {
        return true;
    }
    if !trimmed.chars().any(char::is_whitespace) {
        if trimmed.contains('_') {
            return true;
        }
        let all_lower_slug = trimmed
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
        if all_lower_slug {
            return true;
        }
    }
    false
}

/// Matches internal numbered identifiers such as `hero-2`, `seat-1`, or `npc_3` in any ASCII case.
fn is_indexed_internal_id(text: &str) -> bool {
    let Some((prefix, suffix)) = text.split_once(['-', '_']) else {
        return false;
    };
    !suffix.is_empty()
        && suffix.bytes().all(|byte| byte.is_ascii_digit())
        && matches!(
            prefix.to_ascii_lowercase().as_str(),
            "hero" | "seat" | "npc" | "player" | "actor"
        )
}

/// The ids whose names the character `hero` knows (`persona::known_names`: the names learned, and
/// the party's); none when its state cannot be read.
pub(crate) async fn known_to(state: &Arc<AppState>, hero: &str) -> Vec<String> {
    let party = party_personas(state).await;
    let (reader, hero) = (Arc::clone(state), hero.to_owned());
    run_blocking(
        move || {
            let known =
                crate::persona::known_names(&crate::persona::load_state(&reader, &hero), &party);
            Ok::<_, ()>(known)
        },
        (),
    )
    .await
    .unwrap_or_default()
}

/// What a hero who knows the names `known` calls the persona of `summary`: their name when it is
/// known, else what they do.
pub(crate) fn label_for(summary: &crate::persona::PersonaSummary, known: &[String]) -> String {
    if known.contains(&summary.id) {
        summary.display_name.clone()
    } else {
        unnamed_label(&summary.job)
    }
}

/// What someone whose name the hero has not learned is called: by what they do, as the persona's
/// job says it, without the full stop a job written as a sentence ends with.
fn unnamed_label(job: &str) -> String {
    let job = job.trim();
    format!("The {}", job.strip_suffix('.').unwrap_or(job))
}

/// The story as the character `persona` lives it: their name, the active place, the picture the
/// shared screen shows, the lines heard so far and their own latest thought.
pub(super) async fn story_of(state: &Arc<AppState>, seat: u64, persona: &str) -> SeatStory {
    let hero = hero_name(state, persona).await;
    let reader = Arc::clone(state);
    // A place that cannot be read is written by `active_place_name`; a stopped task is no place.
    let place = run_blocking(
        move || Ok::<_, ()>(crate::world::active_place_name(&reader)),
        (),
    )
    .await
    .ok()
    .flatten();
    let backdrop = match state.playground().scene_backdrop() {
        Edit::Set(image) => Some(image),
        Edit::Keep | Edit::Clear => None,
    };
    // A close-up cuts away from the room for a while: the thought had on the room stays up.
    let shown = backdrop.as_ref().and_then(|image| match image.plate {
        df_playground::fixture::PlateKind::CloseUp => None,
        _ => Some(image.media.as_str()),
    });
    let thought = state.seats().talk().thought_of(persona, shown);
    let plate = backdrop.map(|image| image.media);
    let heard = state
        .seats()
        .talk()
        .story_lines_for_seat(Some(seat), persona);
    // A speaker is shown by the name the hero knows them by, never by an id; the names are read
    // once for the whole story.
    let names = speaker_names(state, persona, &heard, Some(&hero)).await;
    let lines = heard
        .into_iter()
        .zip(names)
        .map(|(line, name)| {
            let you = line.you
                || (line.speaker.is_some()
                    && name != UNKNOWN_SPEAKER
                    && !is_opaque_speaker_id(&hero)
                    && name == hero);
            let speaker = match (&line.speaker, you) {
                (None, false) => None,
                (_, true) => Some(hero.clone()),
                (Some(_), false) => Some(name),
            };
            StoryLine {
                you,
                speaker,
                ..line
            }
        })
        .collect();
    SeatStory {
        hero,
        place,
        plate,
        lines,
        thought,
    }
}

/// `seat`'s talking by voice: its own switch, and whether speech to text is set up at all.
fn stt_of(state: &AppState, seat: u64) -> SeatStt {
    SeatStt {
        on: state.seats().talk().stt_on(seat),
        available: state
            .speech()
            .is_some_and(crate::speech::Speech::stt_available),
    }
}

/// The seat's own switch for talking by voice (`SeatAction::Voice`): off until the player turns
/// it on; the host's restart and a seat changing hands turn it off again.
pub(super) fn set_voice(state: &AppState, seat: u64, on: bool) -> SeatStt {
    state.seats().talk().set_stt(seat, on);
    state.record_line(format!("SEAT stt seat={seat} on={on}"));
    stt_of(state, seat)
}
