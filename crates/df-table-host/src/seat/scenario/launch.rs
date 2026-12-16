//! Scenario run lifecycle: launching the runner, pausing and saving mid-adventure, handling
//! start failures, unbinding seat personas, and returning the table to the lobby.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use df_playground::seat::wire::{DayEnd, PendingChronicleOffer};

use super::prepare::{
    HeroLaunch, Prepared, hero_looks, look_key, party_of, prepare, snapshot_carry_over,
};
use super::process::{filtered_scenario_env, is_non_dev_scenario_profile, kill_tree};
use super::{
    Ended, PREPARE_FAILED_STATUS, Running, SCENARIO_DIRECTORY, STORY_NOT_READY, Scenario,
    hero_of_persona, kit_for_day, new_run_token, persona_of, seats_text, token_prefix,
};
use crate::engine::request::ForceRequest;
use crate::io_cause::IoCause;
use crate::seat::adventure::AdventureMode;
use crate::seat::book::Book;
use crate::seat::request::SeatError;
use crate::seat::{key, room, saves, story_scenario, table};
use crate::state::AppState;

/// The lobby's gathering state (`df_table::lobby`), named as the engine's force takes it.
const LOBBY_GATHERING: &str = "gathering";
/// The start cause of a free-roam day whose runner could not make it ready.
const DAY_NOT_READY: &str = "day_not_ready";

/// Pauses the running story adventure, saves its full state and history to disk, stops the runner
/// cleanly, unbinds the party and returns the table to the lobby with `DayEnd::Paused`.
pub(crate) async fn pause_save(
    app: &Arc<AppState>,
    scenario: &Scenario,
) -> Result<saves::SavedAdventure, SeatError> {
    let heroes = scenario.running_heroes().await;
    let active_id = app.seats().active_save_id().unwrap_or_else(|| {
        saves::new_save_id(df_table::ports::Clock::now_ms(&crate::observe::WallClock))
    });
    let runner_state = app.seats().runner_state().unwrap_or_default();
    let save = saves::capture_live(app, active_id, heroes, runner_state, true).await?;
    let stopped = scenario.running.lock().await.take();
    let party = match stopped {
        Some(running) if !running.task.is_finished() => {
            let tree = match running.pid {
                Some(pid) => kill_tree(pid).await,
                None => "unknown",
            };
            running.task.abort();
            app.record_line_and_echo(format!("SCENARIO paused save={} tree={tree}", save.id));
            running.party
        }
        _ => Vec::new(),
    };
    app.seats().set_active_save_id(None);
    app.seats().set_runner_state(None);
    if !party.is_empty() {
        scenario.set_ended(Some(Ended {
            end: DayEnd::Paused,
            cause: None,
            party: party
                .iter()
                .map(|(seat, persona)| (*seat, Some(persona.clone())))
                .collect(),
        }));
        for (seat, persona) in &party {
            unbind(app, *seat, persona).await;
            let _ = app.seats().talk().drop_talk(*seat);
        }
        clear_paused_screen(app).await;
        if let Some((first, _)) = party.first() {
            back_to_lobby(app, *first).await;
        }
    }
    Ok(save)
}

/// Clears live-story chrome (story mark, clue tray, inventory, turn/updating title, party strip)
/// when pausing back to the lobby.
async fn clear_paused_screen(app: &AppState) {
    let _ = crate::playground::apply_scene_changes(
        app,
        vec![
            df_playground::scene::SceneChange::ClearStory {},
            df_playground::scene::SceneChange::ClearClues {},
            df_playground::scene::SceneChange::ClearInventory {},
        ],
    )
    .await;
    let _ = crate::playground::apply_scene_changes(
        app,
        vec![df_playground::scene::SceneChange::Screen {
            edit: df_playground::lobby::change::ScreenEdit::RoleplaySet {
                roleplay: df_playground::lobby::change::RoleplayEdit {
                    title_remove: true,
                    ..df_playground::lobby::change::RoleplayEdit::default()
                },
            },
        }],
    )
    .await;
    let _ = crate::playground::apply_scene_changes(
        app,
        vec![df_playground::scene::SceneChange::PartyClear {}],
    )
    .await;
}

/// Records that the day did not start for the seats of `party`, whose seat views say so, and
/// clears each seat's binding to the day's persona.
pub(crate) async fn not_started(app: &Arc<AppState>, party: &[(u64, Option<String>)], cause: &str) {
    let Some(first) = party.first().map(|(seat, _)| *seat) else {
        return;
    };
    app.record_line_and_echo(format!(
        "SCENARIO start_failed cause={cause} seat={first} seats={}",
        seats_text(party.iter().map(|(seat, _)| *seat))
    ));
    if let Some(scenario) = app.seats().scenario() {
        scenario.set_ended(Some(Ended {
            end: DayEnd::NotStarted,
            party: party.to_vec(),
            cause: Some(cause.to_owned()),
        }));
    }
    for (seat, persona) in party {
        if let Some(persona) = persona {
            unbind(app, *seat, persona).await;
        }
    }
    back_to_lobby(app, first).await;
}

/// Puts the table back in the lobby, gathering with nobody ready, once a seat's day ended: the
/// scene's machine stops and the lobby takes the focus (`engine force` with `clear_scene`; the
/// seats stay seated), so the players can change hero, get ready and start another day without a
/// host restart. Creation opens for the next start as the lobby gathers again. One `SCENARIO
/// lobby seat= result=gathering|already|<error>` line.
async fn back_to_lobby(app: &Arc<AppState>, seat: u64) {
    let result = async {
        let engine = app.engine()?;
        let view = table::quiet_view(engine, seat).await?;
        if table::is_gathering(&view) {
            return Ok(false);
        }
        engine
            .force(ForceRequest {
                machine: df_table::lobby::MACHINE_ID.to_owned(),
                state: LOBBY_GATHERING.to_owned(),
                payload: None,
                clear_scene: true,
            })
            .await?;
        Ok::<_, SeatError>(true)
    }
    .await;
    let reopened = matches!(result, Ok(true));
    let result = match &result {
        Ok(true) => "gathering",
        Ok(false) => "already",
        Err(error) => error.key(),
    };
    app.record_line_and_echo(format!("SCENARIO lobby seat={seat} result={result}"));
    // The lobby opens again: release any creation start claim so players can edit or re-ready,
    // and issue a new room code for phones still to come.
    if reopened {
        let _ = crate::creation::release_start(app).await;
        app.seats().renew_code();
        room::open_lobby(app).await;
    }
}

/// Clears `seat`'s binding to the day's `persona`: Start binds it again.
async fn unbind(app: &AppState, seat: u64, persona: &str) {
    let unbound = async {
        let mut open = app.seats().open().await?;
        let bound = open
            .books()
            .record_at(seat)
            .is_some_and(|record| record.persona.as_deref() == Some(persona));
        if bound {
            open.books().bind_persona(seat, None)?;
            open.save(Book::Seats).await?;
        }
        Ok::<_, SeatError>(bound)
    }
    .await;
    match unbound {
        Ok(true) => app.record_line(format!("SCENARIO unbound seat={seat} persona={persona}")),
        Ok(false) => {}
        Err(error) => app.record_line(format!(
            "SCENARIO unbind_failed seat={seat} persona={persona} cause={}",
            error.key()
        )),
    }
}

/// At a host start the table is back in the lobby and no day runs: every seat bound to its
/// hero's day persona is unbound.
pub(crate) async fn clear_bindings(app: &AppState) {
    let bound: Vec<(u64, String)> = match app.seats().open().await {
        Ok(mut open) => open
            .books()
            .records()
            .iter()
            .filter_map(|record| {
                let persona = persona_of(record.hero?);
                (record.persona.as_deref() == Some(persona.as_str()))
                    .then_some((record.seat, persona))
            })
            .collect(),
        Err(error) => {
            app.record_line(format!("SCENARIO unbind_failed cause={}", error.key()));
            return;
        }
    };
    for (seat, persona) in bound {
        unbind(app, seat, &persona).await;
    }
}

/// Starts the day for the party of `launches` (in seat order), unless a run is going already:
/// on the table's beats for free roam, on the stored story's (`story_scenario`) for a story.
pub(crate) async fn launch(
    app: &Arc<AppState>,
    scenario: &Scenario,
    launches: Vec<HeroLaunch>,
    adventure: AdventureMode,
) -> bool {
    let mut running = scenario.running.lock().await;
    if running
        .as_ref()
        .is_some_and(|running| !running.task.is_finished())
    {
        app.record_line("SCENARIO already_running".to_owned());
        return true;
    }
    scenario.set_ended(None);
    scenario.clear_pending_chronicles();
    let party = party_of(&launches);
    let mut prepared = Vec::with_capacity(launches.len());
    for mut launch in launches {
        let persona = persona_of(launch.hero.id);
        if let Some(look) = app.look() {
            if let Err(error) = look.ensure_reference_pack(app, launch.hero.id).await {
                app.record_line_and_echo(format!(
                    "SCENARIO hero_reference_failed hero={} cause={}",
                    launch.hero.id,
                    error.key()
                ));
            } else if let Ok(mut open) = app.seats().open().await
                && let Some(updated) = open.books().hero(launch.hero.id).cloned()
            {
                launch.hero = updated;
            }
        }
        match hero_looks(app, &persona, &launch.hero).await {
            Ok((sheet, look)) => prepared.push(Prepared {
                launch,
                persona,
                sheet,
                look,
            }),
            Err(cause) => {
                not_started(app, &party, cause).await;
                return false;
            }
        }
    }
    let resuming = matches!(adventure, AdventureMode::Resume(_));
    if !resuming {
        // A fresh Start is a fresh journey: the scenario's quests start unoffered, and each hero
        // carries its starting kit and coins alone before the runner reads its bag.
        crate::world::clear_quests(app).await;
        for hero in &prepared {
            if let Err(cause) = kit_for_day(app, hero.launch.hero.id).await {
                not_started(app, &party, cause).await;
                return false;
            }
        }
    }
    let Some(first) = prepared.first() else {
        return false;
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    let mut resume_file: Option<PathBuf> = None;
    let mut save_id_for_run: Option<String> = None;
    let beats = match &adventure {
        AdventureMode::FreeRoam => {
            app.seats().set_active_save_id(None);
            app.seats().set_runner_state(None);
            scenario.beats.clone()
        }
        AdventureMode::Story => {
            let new_id = saves::new_save_id(u64::try_from(stamp).unwrap_or(0));
            app.seats().set_active_save_id(Some(new_id.clone()));
            app.seats().set_runner_state(None);
            save_id_for_run = Some(new_id);
            let heroes = prepared
                .iter()
                .map(|hero| story_scenario::StoryHero {
                    persona: hero.persona.clone(),
                    name: hero.launch.hero.name.clone(),
                    look_key: look_key(&hero.sheet, &hero.look),
                })
                .collect();
            match story_scenario::write(app, heroes, stamp).await {
                Ok(beats) => beats,
                Err(cause) => {
                    not_started(app, &party, cause).await;
                    return false;
                }
            }
        }
        AdventureMode::Resume(save_id) => {
            let dir = saves::saves_directory(app);
            let lookup = save_id.clone();
            let loaded = crate::blocking::run_blocking(
                move || saves::read_save(&dir, &lookup),
                SeatError::Storage {
                    cause: IoCause::Other,
                },
            )
            .await;
            let mut save = match loaded {
                Ok(save) => save,
                Err(_) => {
                    not_started(app, &party, story_scenario::NO_STORY).await;
                    return false;
                }
            };
            let players: Vec<(String, String)> = prepared
                .iter()
                .map(|hero| (hero.persona.clone(), hero.launch.hero.name.clone()))
                .collect();
            let removed = match crate::persona::story::replace_story_players(
                &mut save.story,
                &players,
                |id| hero_of_persona(id).is_some(),
            ) {
                Ok(removed) => removed,
                Err(_) => {
                    not_started(app, &party, story_scenario::NO_STORY).await;
                    return false;
                }
            };
            if !removed.is_empty() {
                if let Some(after) = &save.runner.after
                    && removed.contains(after)
                {
                    save.runner.after = None;
                }
                for ids in save.runner.place_presence.values_mut() {
                    ids.retain(|id| !removed.contains(id));
                }
                app.record_line(format!(
                    "SCENARIO story_resume_players_replaced count={} ids={}",
                    removed.len(),
                    removed.join(",")
                ));
            }
            let seats: Vec<u64> = prepared.iter().map(|hero| hero.launch.seat).collect();
            if saves::restore_live(app, &save, &seats).await.is_err() {
                not_started(app, &party, story_scenario::NO_STORY).await;
                return false;
            }
            // Any hero joining a resumed adventure without an inventory in the saved world
            // receives its starting kit now so bag, shop, and kit-sheet lookups work cleanly.
            for hero in &prepared {
                if !save.world.inventories.contains_key(&hero.persona)
                    && let Err(cause) = kit_for_day(app, hero.launch.hero.id).await
                {
                    not_started(app, &party, cause).await;
                    return false;
                }
            }
            app.seats().set_active_save_id(Some(save.id.clone()));
            app.seats().set_runner_state(Some(save.runner.clone()));
            save_id_for_run = Some(save.id.clone());
            let heroes = prepared
                .iter()
                .map(|hero| story_scenario::StoryHero {
                    persona: hero.persona.clone(),
                    name: hero.launch.hero.name.clone(),
                    look_key: look_key(&hero.sheet, &hero.look),
                })
                .collect();
            match story_scenario::write_resume(app, &save, heroes, stamp).await {
                Ok((beats, resume_json)) => {
                    resume_file = Some(resume_json);
                    beats
                }
                Err(cause) => {
                    not_started(app, &party, cause).await;
                    return false;
                }
            }
        }
    };
    let files =
        crate::blocking::run_blocking(move || prepare(stamp), std::io::ErrorKind::Other.into())
            .await;
    let (runner, log, log_path) = match files {
        Ok(files) => files,
        Err(error) => {
            let cause = IoCause::from_kind(error.kind()).key();
            not_started(app, &party, cause).await;
            return false;
        }
    };
    if is_non_dev_scenario_profile(
        crate::environment::text("DF_ENV").as_deref(),
        crate::environment::text("DF_PROFILE").as_deref(),
    ) {
        app.record_line_and_echo("SCENARIO refused reason=non_dev_profile".to_owned());
        not_started(app, &party, "non_dev_profile").await;
        return false;
    }
    let token = new_run_token();
    let mut command = tokio::process::Command::new(&scenario.shell);
    command
        .env_clear()
        .envs(filtered_scenario_env(std::env::vars_os()))
        .arg(&runner)
        .arg(&beats)
        .env(key::RUN_TOKEN_VARIABLE, &token)
        .env("DF_HOST_PID", std::process::id().to_string())
        .env("DF_RUN_PLAYER", first.launch.seat.to_string())
        .env("DF_RUN_ROAM", &first.persona)
        .env("DF_RUN_HERO_ID", first.launch.hero.id.to_string())
        .env("DF_RUN_HERO_NAME", &first.launch.hero.name)
        .env("DF_RUN_HERO_SPECIES", &first.launch.hero.species)
        .env("DF_RUN_HERO_CLASS", &first.launch.hero.class)
        .env("DF_RUN_HERO_SHEET", &first.sheet)
        .env("DF_RUN_HERO_LOOK", &first.look)
        .env("DF_RUN_HERO_LOOK_KEY", look_key(&first.sheet, &first.look))
        .env(
            "DF_RUN_PLAYERS",
            seats_text(party.iter().map(|(seat, _)| *seat)),
        )
        .envs(prepared.iter().flat_map(Prepared::numbered))
        .env("DF_TABLE_PORT", scenario.port.to_string())
        .env(
            "FRAMES_LOG",
            Path::new(SCENARIO_DIRECTORY).join(format!("frames-{stamp}.log")),
        )
        .env_remove("DF_RUN_TTS")
        .env_remove("DF_RUN_MUSIC")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Ok(root) = std::env::current_dir() {
        command.env("DF_RUN_ROOT", root);
    }
    if let Ok(exe) = std::env::current_exe() {
        command.env("DF_TABLE_EXE", exe);
    }
    if let Some(save_id) = &save_id_for_run {
        command.env("DF_RUN_SAVE_ID", save_id);
    } else {
        command.env_remove("DF_RUN_SAVE_ID");
    }
    if let Some(resume) = &resume_file {
        command.env("DF_RUN_RESUME", resume);
    } else {
        command.env_remove("DF_RUN_RESUME");
    }
    let started = log.try_clone().and_then(|errors| {
        command.stdout(log).stderr(errors);
        command.spawn()
    });
    let mut child = match started {
        Ok(child) => child,
        Err(error) => {
            let cause = IoCause::from_kind(error.kind()).key();
            not_started(app, &party, cause).await;
            return false;
        }
    };
    let pid = child.id();
    app.record_line_and_echo(format!(
        "SCENARIO started seat={} seats={} hero={} persona={} adventure={} beats={} token={} \
         log={}",
        first.launch.seat,
        seats_text(party.iter().map(|(seat, _)| *seat)),
        first.launch.hero.id,
        first.persona,
        adventure.key(),
        beats.display(),
        token_prefix(&token),
        log_path.display()
    ));
    let watcher = Arc::clone(app);
    let played: Vec<(u64, String)> = prepared
        .iter()
        .map(|hero| (hero.launch.seat, hero.persona.clone()))
        .collect();
    let saved_heroes: Vec<saves::SavedHero> = prepared
        .iter()
        .map(|hero| saves::SavedHero {
            hero_id: hero.launch.hero.id,
            persona: hero.persona.clone(),
            name: hero.launch.hero.name.clone(),
            species: hero.launch.hero.species.clone(),
            class: hero.launch.hero.class.clone(),
            look_key: look_key(&hero.sheet, &hero.look),
            portrait: hero.launch.hero.portrait.clone(),
            reference_sheet: (!hero.sheet.is_empty()).then(|| hero.sheet.clone()),
            vitals: None,
            backstory: hero.launch.hero.backstory.clone(),
            base_backstory: hero.launch.hero.base_backstory.clone(),
            base_picks: hero.launch.hero.base_picks.clone(),
            hero_revision: hero.launch.hero.revision,
        })
        .collect();
    let ending = played.clone();
    let task = tokio::spawn(async move {
        // The child is killed when this task is aborted (`kill_on_drop`).
        let status = child.wait().await;
        let end = match status.as_ref().map(std::process::ExitStatus::code) {
            Ok(Some(0)) => DayEnd::Finished,
            Ok(Some(PREPARE_FAILED_STATUS)) => DayEnd::NotStarted,
            _ => DayEnd::Failed,
        };
        let status = status.map_or_else(
            |_| "unknown".to_owned(),
            |status| {
                status
                    .code()
                    .map_or_else(|| "killed".to_owned(), |code| code.to_string())
            },
        );
        let Some(first) = ending.first().map(|(seat, _)| *seat) else {
            return;
        };
        watcher.record_line_and_echo(format!(
            "SCENARIO ended status={status} seat={first} seats={}",
            seats_text(ending.iter().map(|(seat, _)| *seat))
        ));
        if end == DayEnd::Finished {
            // Snapshot per-seat end-of-run chronicle & loot offers before unbinding so each
            // player can choose "Keep in my backstory" or "It never happened".
            if let Some(scenario) = watcher.seats().scenario() {
                let story_file = crate::persona::story::story_path(&watcher);
                let (adv_id, adv_title, clues_found) =
                    match crate::persona::story::read_story(&story_file) {
                        Ok(story) => (
                            story.title.to_ascii_lowercase().replace(' ', "-"),
                            story.title.clone(),
                            story.findings.seen.len(),
                        ),
                        Err(_) => ("adventure".to_owned(), "Tonight's adventure".to_owned(), 0),
                    };
                for (seat, persona) in &ending {
                    if let Some(hero_id) = hero_of_persona(persona) {
                        let earned_carry_over = snapshot_carry_over(&watcher, persona);
                        let summary = if clues_found > 0 {
                            format!(
                                "Completed {adv_title}, uncovering {clues_found} key clues \
                                 along the way."
                            )
                        } else {
                            format!("Completed {adv_title} and lived to tell the tale.")
                        };
                        scenario.set_pending_chronicle(
                            *seat,
                            PendingChronicleOffer {
                                hero_id,
                                adventure_id: adv_id.clone(),
                                title: adv_title.clone(),
                                summary,
                                earned_carry_over,
                                fears_and_scars: Vec::new(),
                            },
                        );
                    }
                }
            }
            // A finished story removes its in-progress save so Continue lists only unfinished runs.
            if let Some(save_id) = watcher.seats().active_save_id() {
                let dir = saves::saves_directory(&watcher);
                let _ = crate::blocking::run_blocking(
                    move || saves::delete_save(&dir, &save_id),
                    SeatError::Storage {
                        cause: IoCause::Other,
                    },
                )
                .await;
            }
            watcher.seats().set_active_save_id(None);
            watcher.seats().set_runner_state(None);
        }
        if let Some(scenario) = watcher.seats().scenario() {
            // A day that did not start says why on every seat of the party, in words.
            let cause = (end == DayEnd::NotStarted).then(|| match adventure {
                AdventureMode::Story | AdventureMode::Resume(_) => STORY_NOT_READY.to_owned(),
                AdventureMode::FreeRoam => DAY_NOT_READY.to_owned(),
            });
            if let Some(cause) = &cause {
                watcher.record_line_and_echo(format!(
                    "SCENARIO start_failed cause={cause} seat={first} seats={}",
                    seats_text(ending.iter().map(|(seat, _)| *seat))
                ));
            }
            scenario.set_ended(Some(Ended {
                end,
                cause,
                party: ending
                    .iter()
                    .map(|(seat, persona)| (*seat, Some(persona.clone())))
                    .collect(),
            }));
        }
        for (seat, persona) in &ending {
            unbind(&watcher, *seat, persona).await;
            // Talk the day never took is dropped with it, and the phone is told by its view.
            let dropped = watcher.seats().talk().drop_talk(*seat);
            if dropped > 0 {
                watcher.record_line(format!("SCENARIO talk_dropped seat={seat} count={dropped}"));
            }
        }
        back_to_lobby(&watcher, first).await;
    });
    *running = Some(Running {
        task,
        pid,
        party: played,
        heroes: saved_heroes,
        token,
    });
    true
}
