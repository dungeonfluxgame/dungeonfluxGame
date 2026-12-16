//! The files the page reads from the host that are not the controls or the canvas: the theme, the
//! list of scenarios and the scenario chosen. A frame says when they changed.

use wasm_bindgen::JsValue;

use super::sound::sync_audio;
use super::state::{
    FixtureLoadError, PageError, THEME_ID, log_error, set_problem, with_app, with_app_mut,
};
use crate::decisions::scene_changed;
use crate::dom::{document, js_message, with_continuity};
use crate::draw_plan::transition_for;
use crate::fixture::{Fixture, FixtureTitle};
#[cfg(feature = "studio")]
use crate::media::HostCapabilities;
use crate::net::fetch_text;
use crate::path;
use crate::timeline::ErrorSource;

fn set_theme(css: &str) -> Result<(), JsValue> {
    let document = document()?;
    let style = document
        .get_element_by_id(THEME_ID)
        .ok_or_else(|| JsValue::from_str("the theme element is missing"))?;
    style.set_text_content(Some(css));
    Ok(())
}

/// Reads each fixture file for the title of its scenario, so the menu can name it. A file that
/// cannot be fetched or read has no title, and the menu shows its file name.
async fn read_titles(names: Vec<String>) -> Vec<FixtureTitle> {
    let mut titles = Vec::with_capacity(names.len());
    for file in names {
        let address = path::fixture_file(&file);
        titles.push(match fetch_text(&address).await {
            Ok(text) => FixtureTitle::read(file, &text),
            Err(error) => {
                log_error(
                    ErrorSource::Asset,
                    &format!("could not read the title of {file}: {error}"),
                );
                FixtureTitle { file, title: None }
            }
        });
    }
    titles
}

/// Whether the host has the `/dev/` routes this page may call (its report, the speech status, the
/// personas): the host says so in `path::CAPABILITIES`, which is asked once for each run of the
/// host. A host that cannot be asked is taken to have none until it can.
#[cfg(feature = "studio")]
pub async fn dev_routes_available() -> bool {
    if let Some(known) = with_app(|app| app.dev_host) {
        return known;
    }
    let capabilities = match fetch_text(path::CAPABILITIES).await {
        Ok(text) => {
            serde_json::from_str::<HostCapabilities>(&text).map_err(|error| error.to_string())
        }
        Err(error) => Err(error.to_string()),
    };
    match capabilities {
        Ok(capabilities) => {
            with_app_mut(|app| {
                app.dev_host = Some(capabilities.dev_surfaces);
                app.dev_speech = Some(capabilities.dev_speech);
            });
            // The join screens drew without the friend picker until the host said.
            super::seat::redraw();
            capabilities.dev_surfaces
        }
        Err(cause) => {
            log_error(
                ErrorSource::Asset,
                &format!("could not read what the host offers: {cause}"),
            );
            false
        }
    }
}

/// Whether the listener this page came from serves the speech status and the personas: the host
/// says so in `path::CAPABILITIES` (`HostCapabilities::dev_speech`). A phone on the player listener
/// is told no, so it never asks for routes that answer 404.
#[cfg(feature = "studio")]
pub async fn dev_speech_available() -> bool {
    dev_routes_available().await && with_app(|app| app.dev_speech == Some(true))
}

/// Reads the theme and the fixture list. The revision of the files is the frame's
/// (`frames::follow_files`).
pub async fn refresh_assets() {
    match fetch_text(path::THEME).await {
        Ok(css) => {
            if let Err(error) = set_theme(&css) {
                log_error(
                    ErrorSource::Asset,
                    &format!("could not set the theme: {}", js_message(&error)),
                );
            }
        }
        Err(error) => set_problem(error),
    }
    match fetch_text(path::FIXTURE_LIST).await {
        Ok(text) => match serde_json::from_str::<Vec<String>>(&text) {
            Ok(names) => {
                let fixtures = read_titles(names).await;
                with_app_mut(|app| {
                    app.connection_problem = None;
                    app.fixtures = fixtures;
                });
            }
            Err(error) => set_problem(PageError::not_read(path::FIXTURE_LIST, "a list")(error)),
        },
        Err(error) => set_problem(error),
    }
    #[cfg(feature = "studio")]
    refresh_room_code().await;
}

#[cfg(feature = "studio")]
#[derive(serde::Deserialize)]
struct DevPlayersRoomCode {
    room_code: String,
}

#[cfg(feature = "studio")]
pub async fn prefill_dev_room_code() -> Option<String> {
    let text = fetch_text(path::DEV_PLAYERS).await.ok()?;
    let crate::dev_reply::DevReply::Done { value } =
        serde_json::from_str::<crate::dev_reply::DevReply<DevPlayersRoomCode, String>>(&text)
            .ok()?
    else {
        return None;
    };
    crate::lobby::model::room_code(&value.room_code)
}

/// Fetches the table's active room code from `/dev/players` on dev hosts so the shared TV
/// displays it prominently whenever a phone is unjoined or on Home/Lobby in Both/Table mode.
#[cfg(feature = "studio")]
pub async fn refresh_room_code() {
    let is_phone = with_app(|app| app.role == crate::role::PageRole::Phone);
    if is_phone || !dev_routes_available().await {
        return;
    }
    let next = prefill_dev_room_code().await;
    if next.is_none() {
        return;
    }
    let changed = with_app_mut(|app| {
        if app.room_code == next {
            false
        } else {
            app.room_code = next;
            true
        }
    });
    if changed {
        super::page::redraw_tv_room_code();
    }
}

/// Reads the fixture the controls name, draws nothing, and sets the transition for the next draw
/// when the scene has changed.
pub async fn load_selected_fixture() {
    let Some(name) = with_app(|app| app.controls.fixture.clone()) else {
        with_app_mut(|app| {
            app.fixture = None;
            app.loaded_name = None;
            app.reshow();
        });
        return;
    };
    let address = path::fixture_file(&name);
    let loaded = match fetch_text(&address).await {
        Ok(text) => Fixture::parse(&text).map_err(|error| FixtureLoadError::Invalid {
            name: name.clone(),
            error,
        }),
        Err(error) => Err(FixtureLoadError::Fetch(error)),
    };
    with_app_mut(|app| {
        let transition = transition_for(app.loaded_name.as_deref(), &name, app.controls.transition);
        if scene_changed(app.loaded_name.as_deref(), &name) {
            with_continuity(|continuity| continuity.forget());
        }
        if transition.is_some() {
            app.pending_transition = transition;
        }
        app.fixture = Some(loaded);
        app.loaded_name = Some(name);
        app.reshow();
    });
    // A scene brings its own music, so the soundtrack changes with it.
    sync_audio();
}
