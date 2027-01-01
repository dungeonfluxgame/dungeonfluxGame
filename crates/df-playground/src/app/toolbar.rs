//! The toolbar: the scenario, the devices shown, what to simulate (a status and the reading pace),
//! the overlays on the screen and the sound. Each control only names the action a click or a
//! change on it asks for; `events` turns that into a change sent to the host.
//!
//! Controls come in groups that never break inside, laid out in two tiers (see [`toolbar`]), and
//! three kinds look different: a choice of one (a segment of options), an on/off switch, and a
//! one-shot action.

use std::cell::{Cell, RefCell};

use gloo_timers::future::TimeoutFuture;
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Document, Element};

use super::sound::VOLUME_ACTION;
use super::state::{App, try_with_app};
use crate::audio;
use crate::controls::{
    Controls, Device, FIXTURE_STATUS_KEY, FrameLimit, StageResolution, Switch, TransitionStyle,
    ZoomLimit,
};
use crate::copy::{ReadingPace, STATUS_KEYS};
use crate::dom::{append, element, now_ms, option, select, text_element};
use crate::media::AudioState;
use crate::net::{fetch_text, post_json};
use crate::page_log;
use crate::path::{BATTLE_LEVELS, DEV_BATTLE_CONFIG, DEV_BATTLE_VIEW};
use crate::timeline::ErrorSource;
use crate::view::kit::{kit_button, kit_toggle_button};

/// A labelled control inside a group: the small label, then the control.
fn field(document: &Document, label: &str, control: &Element) -> Result<Element, JsValue> {
    let field = element(document, "label", "studio-field")?;
    append(
        &field,
        &text_element(document, "span", "studio-sublabel", label)?,
    )?;
    append(&field, control)?;
    Ok(field)
}

/// A group of controls under a small label. Rows of the toolbar break only between groups.
fn group(document: &Document, label: &str, children: &[Element]) -> Result<Element, JsValue> {
    let group = element(document, "div", "studio-group")?;
    group.set_attribute("role", "group")?;
    group.set_attribute("aria-label", label)?;
    append(
        &group,
        &text_element(document, "span", "studio-label", label)?,
    )?;
    let controls = element(document, "div", "studio-controls")?;
    for child in children {
        append(&controls, child)?;
    }
    append(&group, &controls)?;
    Ok(group)
}

/// A choice of one: the options of a segment, the chosen one filled. `label` names the segment
/// as a group of its own; it is `None` when the group around it already says the same.
fn segment(
    document: &Document,
    label: Option<&str>,
    options: &[(String, &str, bool)],
) -> Result<Element, JsValue> {
    let segment = element(document, "div", "studio-segment")?;
    if let Some(label) = label {
        segment.set_attribute("role", "group")?;
        segment.set_attribute("aria-label", label)?;
    }
    for (action, text, chosen) in options {
        append(&segment, &segment_option(document, action, text, *chosen)?)?;
    }
    Ok(segment)
}

fn segment_option(
    document: &Document,
    action: &str,
    label: &str,
    chosen: bool,
) -> Result<Element, JsValue> {
    kit_toggle_button(
        document,
        "studio-option",
        "studio-option",
        label,
        chosen,
        Some(action),
    )
}

/// The switches that stand for the speech provider: when the host says it is not set up they show
/// as unavailable, yet stay clickable so the saved value still works.
const SPEECH_SWITCHES: [Switch; 3] = [Switch::Tts, Switch::Stt, Switch::Music];

/// The attribute of a switch's button that says its provider is not set up.
const UNAVAILABLE_ATTRIBUTE: &str = "data-unavailable";

/// The button of a switch, lit exactly when the host holds the setting on. A switch whose provider
/// is not set up (`unavailable`, the reason) says so.
fn switch(
    document: &Document,
    which: Switch,
    controls: &Controls,
    unavailable: Option<&str>,
) -> Result<Element, JsValue> {
    let action = format!("toggle:{}", which.key());
    let on = which.is_on(controls);
    let button = kit_toggle_button(
        document,
        "studio-switch",
        "studio-switch",
        which.words(),
        on,
        Some(&action),
    )?;
    mark_unavailable(&button, unavailable)?;
    Ok(button)
}

/// Marks a switch's button unavailable with its reason as the tooltip, or clears the mark.
fn mark_unavailable(button: &Element, reason: Option<&str>) -> Result<(), JsValue> {
    match reason {
        Some(reason) => {
            button.set_attribute(UNAVAILABLE_ATTRIBUTE, "true")?;
            button.set_attribute("title", reason)
        }
        None => {
            button.remove_attribute(UNAVAILABLE_ATTRIBUTE)?;
            button.remove_attribute("title")
        }
    }
}

/// Marks the voice switches again from what the host last said about speech, in place, for the
/// answer that comes after the toolbar was drawn.
pub fn refresh_speech_switches() {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let Some(reason) = try_with_app(super::voice::speech_unavailable) else {
        return;
    };
    for which in SPEECH_SWITCHES {
        let selector = format!("[data-action=\"toggle:{}\"]", which.key());
        if let Ok(Some(button)) = document.query_selector(&selector)
            && let Err(error) = mark_unavailable(&button, reason.as_deref())
        {
            page_log::note_error(ErrorSource::Draw, &crate::dom::js_message(&error));
        }
    }
}

/// A switch of the speech provider, marked from what the host said about speech.
fn speech_switch(document: &Document, which: Switch, app: &App) -> Result<Element, JsValue> {
    switch(
        document,
        which,
        &app.controls,
        super::voice::speech_unavailable(app).as_deref(),
    )
}

fn action_button(document: &Document, action: &str, label: &str) -> Result<Element, JsValue> {
    kit_button(document, "studio-action", label, Some(action), false)
}

#[derive(Debug, Clone, Deserialize)]
struct BattleLevelEntry {
    id: String,
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct BattleLevelsReply {
    #[serde(default)]
    levels: Vec<BattleLevelEntry>,
}

#[derive(Debug, Serialize)]
struct BattleConfigRequest<'a> {
    level: &'a str,
    preset: &'a str,
    restart: bool,
}

#[derive(Debug, Serialize)]
struct BattleViewConfigureRequest<'a> {
    action: &'a str,
    level: &'a str,
    title: &'a str,
    preset: &'a str,
    replay_id: &'a str,
    resume_live: bool,
}

thread_local! {
    static BATTLE_LEVELS_CACHE: RefCell<Vec<BattleLevelEntry>> = const { RefCell::new(Vec::new()) };
    static BATTLE_LEVELS_LOADING: Cell<bool> = const { Cell::new(false) };
    static SELECTED_BATTLE_LEVEL: RefCell<Option<String>> = const { RefCell::new(None) };
    /// `false` = Cinematic switching follow view, `true` = Zoomed-out Battlefield overview.
    static BATTLE_CAMERA_WIDE: Cell<bool> = const { Cell::new(false) };
}

fn sync_battle_camera_mode(document: &Document) {
    let wide = BATTLE_CAMERA_WIDE.with(Cell::get);
    let key = if wide { "battlefield" } else { "cinematic" };
    post_battle_frame_message(document, &format!("df:cam:{key}"));
    for (mode, pressed) in [("cinematic", !wide), ("battlefield", wide)] {
        let selector = format!("[data-action=\"battle:cam:{mode}\"]");
        if let Ok(Some(button)) = document.query_selector(&selector) {
            let value = if pressed { "true" } else { "false" };
            if button.get_attribute("aria-pressed").as_deref() != Some(value) {
                let _ = button.set_attribute("aria-pressed", value);
            }
        }
    }
}

/// Switches the live 3D battle camera between Cinematic switching view (`wide = false`) and
/// zoomed-out Battlefield overview (`wide = true`) without reloading WebGPU.
pub fn set_battle_camera_wide(wide: bool) {
    BATTLE_CAMERA_WIDE.with(|slot| slot.set(wide));
    if let Some(document) = web_sys::window().and_then(|w| w.document()) {
        sync_battle_camera_mode(&document);
    }
}

fn active_battle_level_id(app: &App) -> Option<String> {
    SELECTED_BATTLE_LEVEL
        .with(|slot| slot.borrow().clone())
        .or_else(|| {
            app.shown
                .as_deref()
                .and_then(|res| res.as_ref().ok())
                .and_then(|fixture| fixture.tv.active_battle.as_ref())
                .map(|battle| battle.level.clone())
        })
}

fn populate_battle_level_select(menu: &Element, chosen: Option<&str>) -> Result<(), JsValue> {
    menu.set_inner_html("");
    let Some(document) = menu.owner_document() else {
        return Ok(());
    };
    let entries = BATTLE_LEVELS_CACHE.with(|cache| cache.borrow().clone());
    if entries.is_empty() {
        let label = chosen.unwrap_or("Loading levels…");
        let item = option(&document, chosen.unwrap_or(""), label, true)?;
        append(menu, &item)?;
        return Ok(());
    }
    let effective = chosen.unwrap_or(entries[0].id.as_str());
    for entry in &entries {
        let display = if entry.name.trim().is_empty() {
            entry.id.as_str()
        } else {
            entry.name.trim()
        };
        let item = option(&document, &entry.id, display, entry.id == effective)?;
        item.set_attribute("title", &entry.id)?;
        append(menu, &item)?;
    }
    Ok(())
}

fn ensure_battle_levels_loaded() {
    let already = BATTLE_LEVELS_CACHE.with(|c| !c.borrow().is_empty())
        || BATTLE_LEVELS_LOADING.with(Cell::get);
    if already {
        return;
    }
    BATTLE_LEVELS_LOADING.with(|flag| flag.set(true));
    spawn_local(async {
        let fetched = fetch_text(BATTLE_LEVELS).await;
        BATTLE_LEVELS_LOADING.with(|flag| flag.set(false));
        let Ok(body) = fetched else {
            return;
        };
        let Ok(parsed) = serde_json::from_str::<BattleLevelsReply>(&body) else {
            return;
        };
        if parsed.levels.is_empty() {
            return;
        }
        BATTLE_LEVELS_CACHE.with(|cache| *cache.borrow_mut() = parsed.levels);
        let Some(document) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        let chosen = try_with_app(active_battle_level_id).flatten();
        if let Ok(Some(menu)) = document.query_selector("[data-action=\"battle:level\"]") {
            let _ = populate_battle_level_select(&menu, chosen.as_deref());
        }
    });
}

/// Switches the live 3D battle scene to `level_id` at runtime via `df-battle` and roleplay Lua
/// battle view configuration (`warband` 10v10 preset, live playable mode).
pub fn select_battle_level(level_id: String) {
    let trimmed = level_id.trim().to_owned();
    if trimmed.is_empty() {
        return;
    }
    SELECTED_BATTLE_LEVEL.with(|slot| *slot.borrow_mut() = Some(trimmed.clone()));
    let title = BATTLE_LEVELS_CACHE.with(|cache| {
        cache
            .borrow()
            .iter()
            .find(|entry| entry.id == trimmed)
            .map(|entry| entry.name.trim().to_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| format!("Battle {trimmed}"))
    });
    spawn_local(async move {
        let cfg_body = serde_json::to_string(&BattleConfigRequest {
            level: &trimmed,
            preset: "warband",
            restart: true,
        })
        .unwrap_or_default();
        if !cfg_body.is_empty() {
            let _ = post_json(DEV_BATTLE_CONFIG, &cfg_body).await;
        }
        let view_body = serde_json::to_string(&BattleViewConfigureRequest {
            action: "configure",
            level: &trimmed,
            title: &title,
            preset: "warband",
            replay_id: "",
            resume_live: true,
        })
        .unwrap_or_default();
        if !view_body.is_empty()
            && let Err(error) = post_json(DEV_BATTLE_VIEW, &view_body).await
        {
            page_log::note_error(ErrorSource::Net, &error.to_string());
        }
    });
}

/// The scenario menu: each option shows the scenario's title, or its file name when the file is
/// not a valid scenario, and keeps the file name as its value and its tooltip.
fn scenario_field(document: &Document, app: &App) -> Result<Element, JsValue> {
    let menu = select(document, "Scenario", "fixture")?;
    let chosen = app.controls.fixture.as_deref().unwrap_or("");
    for fixture in &app.fixtures {
        let text = fixture.title.as_deref().unwrap_or(&fixture.file);
        let item = option(document, &fixture.file, text, fixture.file == chosen)?;
        item.set_attribute("title", &fixture.file)?;
        append(&menu, &item)?;
    }
    let has_battle = chosen.starts_with("battle_scene")
        || app
            .shown
            .as_deref()
            .and_then(|res| res.as_ref().ok())
            .is_some_and(|fixture| fixture.tv.active_battle.is_some());
    if has_battle {
        ensure_battle_levels_loaded();
        let level_menu = select(document, "Battle level", "battle:level")?;
        let active_level = active_battle_level_id(app);
        populate_battle_level_select(&level_menu, active_level.as_deref())?;
        let level_field = field(document, "Level", &level_menu)?;
        let wide = BATTLE_CAMERA_WIDE.with(Cell::get);
        let cam_options = [
            ("battle:cam:cinematic".to_owned(), "Cinematic", !wide),
            ("battle:cam:battlefield".to_owned(), "Battlefield", wide),
        ];
        let cam_field = element(document, "div", "studio-field")?;
        append(
            &cam_field,
            &text_element(document, "span", "studio-sublabel", "Camera")?,
        )?;
        append(
            &cam_field,
            &segment(document, Some("Battle camera view"), &cam_options)?,
        )?;
        group(document, "Scenario", &[menu, level_field, cam_field])
    } else {
        group(document, "Scenario", &[menu])
    }
}

fn view_segment(document: &Document, app: &App) -> Result<Element, JsValue> {
    let options = [
        (Device::Both, "Both"),
        (Device::Tv, "Screen"),
        (Device::Phone, "Phone"),
        (Device::Table, "Table"),
    ]
    .map(|(device, label)| {
        (
            format!("device:{}", device.key()),
            label,
            app.controls.device == device,
        )
    });
    group(document, "View", &[segment(document, None, &options)?])
}

fn transition_label(style: TransitionStyle) -> &'static str {
    match style {
        TransitionStyle::Cut => "Cut",
        TransitionStyle::Fade => "Fade",
        TransitionStyle::Wipe => "Wipe",
    }
}

fn zoom_label(limit: ZoomLimit) -> &'static str {
    match limit {
        ZoomLimit::Model => "Model",
        ZoomLimit::Pixels => "Pixels",
    }
}

/// Stage camera & scene-transition controls: scene transition style and camera zoom ceiling.
fn stage_group(document: &Document, app: &App) -> Result<Element, JsValue> {
    let transitions = TransitionStyle::ALL.map(|style| {
        (
            format!("transition:{}", style.key()),
            transition_label(style),
            app.controls.transition.style == style,
        )
    });
    let transition = element(document, "div", "studio-field")?;
    append(
        &transition,
        &text_element(document, "span", "studio-sublabel", "Transition")?,
    )?;
    append(
        &transition,
        &segment(document, Some("Scene transition"), &transitions)?,
    )?;

    let zooms = ZoomLimit::ALL.map(|limit| {
        (
            format!("zoom:{}", limit.key()),
            zoom_label(limit),
            app.controls.zoom_limit == limit,
        )
    });
    let zoom = element(document, "div", "studio-field")?;
    append(
        &zoom,
        &text_element(document, "span", "studio-sublabel", "Zoom")?,
    )?;
    append(
        &zoom,
        &segment(document, Some("Camera zoom limit"), &zooms)?,
    )?;

    let aspect = switch(document, Switch::Aspect16x9, &app.controls, None)?;

    let resolutions = StageResolution::ALL.map(|res| {
        (
            format!("resolution:{}", res.key()),
            res.label(),
            app.controls.stage_resolution == res,
        )
    });
    let resolution_segment = segment(document, Some("Stage resolution"), &resolutions)?;
    if !app.controls.maintain_aspect_16_9 {
        resolution_segment.set_attribute("data-inactive", "true")?;
        for res in StageResolution::ALL {
            let selector = format!("[data-action=\"resolution:{}\"]", res.key());
            if let Ok(Some(button)) = resolution_segment.query_selector(&selector) {
                button.set_attribute("data-inactive", "true")?;
            }
        }
    }
    let resolution = element(document, "div", "studio-field")?;
    append(
        &resolution,
        &text_element(document, "span", "studio-sublabel", "Resolution")?,
    )?;
    append(&resolution, &resolution_segment)?;

    let fps_options = FrameLimit::ALL.map(|limit| {
        (
            format!("fps:{}", limit.key()),
            limit.label(),
            app.controls.frame_limit == limit,
        )
    });
    let fps = element(document, "div", "studio-field")?;
    append(
        &fps,
        &text_element(document, "span", "studio-sublabel", "FPS")?,
    )?;
    append(
        &fps,
        &segment(document, Some("Frame rate limit"), &fps_options)?,
    )?;

    group(
        document,
        "Stage",
        &[transition, zoom, aspect, resolution, fps],
    )
}

/// Sends a same-origin control message (`df:fps:...`, `df:res:...`) to any mounted
/// `.tv-battle-frame` iframe so Stage changes take effect live without reloading WebGPU.
fn post_battle_frame_message(document: &Document, payload: &str) {
    let Ok(Some(node)) = document.query_selector(".tv-battle-frame") else {
        return;
    };
    let Ok(iframe) = wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlIFrameElement>(node) else {
        return;
    };
    let Some(content_window) = iframe.content_window() else {
        return;
    };
    let Some(origin) = web_sys::window().and_then(|w| w.location().origin().ok()) else {
        return;
    };
    let _ = content_window.post_message(&JsValue::from_str(payload), &origin);
}

fn sync_battle_frame_limit(document: &Document, limit: FrameLimit) {
    post_battle_frame_message(document, &format!("df:fps:{}", limit.battle_fps_param()));
}

fn sync_battle_resolution(
    document: &Document,
    maintain_aspect_16_9: bool,
    resolution: StageResolution,
) {
    let key = if maintain_aspect_16_9 {
        resolution.key()
    } else {
        "auto"
    };
    post_battle_frame_message(document, &format!("df:res:{key}"));
}

/// Syncs the Stage controls (`transition:*`, `zoom:*`, `toggle:aspect_16_9`, `resolution:*`, and
/// `fps:*`) in place from `app.controls`.
pub fn refresh_stage_controls() {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let Some((transition_style, zoom_limit, maintain_aspect_16_9, stage_resolution, frame_limit)) =
        try_with_app(|app| {
            (
                app.controls.transition.style,
                app.controls.zoom_limit,
                app.controls.maintain_aspect_16_9,
                app.controls.stage_resolution,
                app.controls.frame_limit,
            )
        })
    else {
        return;
    };
    for style in TransitionStyle::ALL {
        let selector = format!("[data-action=\"transition:{}\"]", style.key());
        if let Ok(Some(button)) = document.query_selector(&selector) {
            let pressed = if transition_style == style {
                "true"
            } else {
                "false"
            };
            if button.get_attribute("aria-pressed").as_deref() != Some(pressed)
                && let Err(error) = button.set_attribute("aria-pressed", pressed)
            {
                page_log::note_error(ErrorSource::Draw, &crate::dom::js_message(&error));
            }
        }
    }
    for limit in ZoomLimit::ALL {
        let selector = format!("[data-action=\"zoom:{}\"]", limit.key());
        if let Ok(Some(button)) = document.query_selector(&selector) {
            let pressed = if zoom_limit == limit { "true" } else { "false" };
            if button.get_attribute("aria-pressed").as_deref() != Some(pressed)
                && let Err(error) = button.set_attribute("aria-pressed", pressed)
            {
                page_log::note_error(ErrorSource::Draw, &crate::dom::js_message(&error));
            }
        }
    }
    let aspect_selector = format!("[data-action=\"toggle:{}\"]", Switch::Aspect16x9.key());
    if let Ok(Some(button)) = document.query_selector(&aspect_selector) {
        let pressed = if maintain_aspect_16_9 {
            "true"
        } else {
            "false"
        };
        if button.get_attribute("aria-pressed").as_deref() != Some(pressed)
            && let Err(error) = button.set_attribute("aria-pressed", pressed)
        {
            page_log::note_error(ErrorSource::Draw, &crate::dom::js_message(&error));
        }
    }
    for res in StageResolution::ALL {
        let selector = format!("[data-action=\"resolution:{}\"]", res.key());
        if let Ok(Some(button)) = document.query_selector(&selector) {
            let pressed = if stage_resolution == res {
                "true"
            } else {
                "false"
            };
            if button.get_attribute("aria-pressed").as_deref() != Some(pressed)
                && let Err(error) = button.set_attribute("aria-pressed", pressed)
            {
                page_log::note_error(ErrorSource::Draw, &crate::dom::js_message(&error));
            }
            let inactive_result = if maintain_aspect_16_9 {
                button.remove_attribute("data-inactive")
            } else {
                button.set_attribute("data-inactive", "true")
            };
            if let Err(error) = inactive_result {
                page_log::note_error(ErrorSource::Draw, &crate::dom::js_message(&error));
            }
            if let Some(parent) = button.parent_element() {
                let parent_result = if maintain_aspect_16_9 {
                    parent.remove_attribute("data-inactive")
                } else {
                    parent.set_attribute("data-inactive", "true")
                };
                if let Err(error) = parent_result {
                    page_log::note_error(ErrorSource::Draw, &crate::dom::js_message(&error));
                }
            }
        }
    }
    for limit in FrameLimit::ALL {
        let selector = format!("[data-action=\"fps:{}\"]", limit.key());
        if let Ok(Some(button)) = document.query_selector(&selector) {
            let pressed = if frame_limit == limit {
                "true"
            } else {
                "false"
            };
            if button.get_attribute("aria-pressed").as_deref() != Some(pressed)
                && let Err(error) = button.set_attribute("aria-pressed", pressed)
            {
                page_log::note_error(ErrorSource::Draw, &crate::dom::js_message(&error));
            }
        }
    }
    sync_battle_frame_limit(&document, frame_limit);
    sync_battle_resolution(&document, maintain_aspect_16_9, stage_resolution);
    sync_battle_camera_mode(&document);
}

/// Runtime dev-host controls: Lua script hot-reload, the live runtime toggles drawer, and a
/// compact live status pill for reload / toggle feedback.
fn runtime_group(document: &Document) -> Result<Element, JsValue> {
    let reload = action_button(document, "lua:reload", "Reload Lua")?;
    let toggles = kit_toggle_button(
        document,
        "studio-switch",
        "studio-switch",
        "Toggles",
        super::toggles::is_drawer_open(),
        Some("toggles:drawer"),
    )?;
    let status = text_element(document, "span", "studio-lua-status", "")?;
    status.set_attribute("role", "status")?;
    status.set_attribute("aria-live", "polite")?;
    super::toggles::apply_lua_status(&status)?;
    group(document, "Runtime", &[reload, toggles, status])
}

/// The words a status key shows in the menu: its key in sentence case.
fn status_label(key: &str) -> String {
    let words = key.replace('_', " ");
    let mut letters = words.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => words,
    }
}

fn pace_label(pace: ReadingPace) -> &'static str {
    match pace {
        ReadingPace::Slow => "Slow",
        ReadingPace::Normal => "Normal",
        ReadingPace::Fast => "Fast",
    }
}

/// The status to try and the reading pace. A status other than the scenario's own marks its menu
/// as changed, so an override is visible.
fn simulate_group(document: &Document, app: &App) -> Result<Element, JsValue> {
    let status = &app.controls.status_key;
    let menu = select(document, "Status", "status")?;
    append(
        &menu,
        &option(
            document,
            FIXTURE_STATUS_KEY,
            "As in scenario",
            status == FIXTURE_STATUS_KEY,
        )?,
    )?;
    for key in STATUS_KEYS {
        append(
            &menu,
            &option(document, key, &status_label(key), status == key)?,
        )?;
    }
    if status != FIXTURE_STATUS_KEY {
        menu.set_attribute("data-modified", "true")?;
    }
    let paces = ReadingPace::ALL.map(|pace| {
        (
            format!("pace:{}", pace.key()),
            pace_label(pace),
            app.controls.pace == pace,
        )
    });
    let pace = element(document, "div", "studio-field")?;
    append(
        &pace,
        &text_element(document, "span", "studio-sublabel", "Pace")?,
    )?;
    append(&pace, &segment(document, Some("Reading pace"), &paces)?)?;
    group(
        document,
        "Simulate",
        &[field(document, "Status", &menu)?, pace],
    )
}

/// The two voice switches: lines spoken aloud (text to speech) and questions taken by voice
/// (speech to text). The host keeps them, so the dev CLI and every page see the same ones.
fn speech_switches(document: &Document, app: &App) -> Result<Element, JsValue> {
    group(
        document,
        "Speech",
        &[
            speech_switch(document, Switch::Tts, app)?,
            speech_switch(document, Switch::Stt, app)?,
        ],
    )
}

fn overlay_switches(document: &Document, app: &App) -> Result<Element, JsValue> {
    let controls = &app.controls;
    group(
        document,
        "Overlays",
        &[
            switch(document, Switch::Unavailable, controls, None)?,
            switch(document, Switch::Grid, controls, None)?,
            switch(document, Switch::Sam, controls, None)?,
        ],
    )
}

/// The sound: a button that lets the browser play sound, and once it has, a plain "Audio unlocked"
/// (the browser's permission, not the Sound switch: that one mutes); then the host's switches
/// (all sound, the music) and master volume.
fn sound_control(document: &Document, app: &App) -> Result<Element, JsValue> {
    let control = if audio::state() == AudioState::Unlocked {
        let state = text_element(document, "span", "studio-state", "Audio unlocked")?;
        state.set_attribute("role", "status")?;
        state
    } else {
        action_button(document, "audio:unlock", "Enable sound")?
    };
    let prefs = app.controls.audio;
    let volume = element(document, "input", "studio-volume")?;
    for (name, value) in [
        ("type", "range"),
        ("min", "0"),
        ("max", "100"),
        ("step", "1"),
        ("aria-label", "Volume"),
        ("data-action", VOLUME_ACTION),
    ] {
        volume.set_attribute(name, value)?;
    }
    volume.set_attribute("value", &prefs.volume_percent.to_string())?;
    group(
        document,
        "Sound",
        &[
            control,
            switch(document, Switch::Sound, &app.controls, None)?,
            speech_switch(document, Switch::Music, app)?,
            field(document, "Volume", &volume)?,
        ],
    )
}

/// The attribute of the plate timer that says whether a watch runs, for its dot to be lit only
/// then.
const RUNNING_ATTRIBUTE: &str = "data-running";

/// How often the plate timer's words are read again: once a second, so it never changes faster.
const PLATE_TICK_MS: u32 = 1_000;

thread_local! {
    /// The host clock of the plate timer last read and the page's clock when it was first seen,
    /// so the countdown runs on between the host's replies; and whether the tick runs.
    static PLATE_SEEN: Cell<Option<(u64, f64)>> = const { Cell::new(None) };
    static PLATE_TICKING: Cell<bool> = const { Cell::new(false) };
}

/// Notes that the page took a reply of the host whose plate timer carries `host_ms`, so the timer
/// counts on from the moment the reply came, not from the next tick.
pub fn note_plate_reply(host_ms: u64) {
    let page_ms = now_ms().unwrap_or_default();
    PLATE_SEEN.with(|seen| seen.set(Some((host_ms, page_ms))));
}

/// Writes the plate timer's words into the toolbar now, when they changed. The tick, a reply of the
/// host and a page shown again all call it, so the words are never older than the last of them.
/// The state being in use is skipped, not waited for: a panic here would end the tick for good.
pub fn refresh_plate() {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let Ok(Some(timer)) = document.query_selector(".studio-plate") else {
        return;
    };
    let Some((words, running)) = try_with_app(|app| (plate_words(app), app.controls.plate.running))
    else {
        return;
    };
    if timer.text_content().as_deref() != Some(words.as_str()) {
        timer.set_text_content(Some(&words));
    }
    if let Err(error) = timer.set_attribute(RUNNING_ATTRIBUTE, &running.to_string()) {
        page_log::note_error(ErrorSource::Draw, &crate::dom::js_message(&error));
    }
    refresh_stage_controls();
}

/// The plate timer's words now: the host's timer, as many milliseconds on as the page has run
/// since it took that reply.
fn plate_words(app: &App) -> String {
    let plate = &app.controls.plate;
    let page_ms = now_ms().unwrap_or_default();
    let seen = PLATE_SEEN.with(|seen| match seen.get() {
        Some((host_ms, page_seen)) if host_ms == plate.now_ms => page_seen,
        _ => {
            seen.set(Some((plate.now_ms, page_ms)));
            page_ms
        }
    });
    // A float of whole milliseconds since a moment before it, never negative.
    let elapsed_ms = (page_ms - seen).max(0.0) as u64;
    plate.shown_text(elapsed_ms)
}

/// The plate timer: the frame watch's schedule as the host says it (the page works out none), a
/// countdown to the next scheduled frame, the frame being made and the last frame's kind and age.
/// A tick, started once, rewrites its words once a second, only when they changed.
/// A page that was hidden is caught up when it is shown (`events::on_visibility_change`).
fn plate_timer(document: &Document, app: &App) -> Result<Element, JsValue> {
    let timer = text_element(
        document,
        "span",
        "studio-state studio-plate",
        &plate_words(app),
    )?;
    // A timer is not read out on every change.
    timer.set_attribute("role", "timer")?;
    timer.set_attribute(RUNNING_ATTRIBUTE, &app.controls.plate.running.to_string())?;
    if !PLATE_TICKING.with(|ticking| ticking.replace(true)) {
        spawn_local(async {
            loop {
                TimeoutFuture::new(PLATE_TICK_MS).await;
                refresh_plate();
            }
        });
    }
    group(document, "Plate", &[timer])
}

/// The toolbar in two tiers: the deck steers the show (scenario, view, stage, runtime) and the
/// rail under it watches and tunes it (simulate, overlays, sound, speech, plate). The last group
/// of each tier keeps to its right edge.
pub fn toolbar(document: &Document, app: &App) -> Result<Element, JsValue> {
    let bar = element(document, "header", "studio-bar")?;
    let deck = element(document, "div", "studio-tier studio-tier-primary")?;
    append(
        &deck,
        &text_element(document, "h1", "studio-title", "Playground")?,
    )?;
    append(&deck, &scenario_field(document, app)?)?;
    append(&deck, &view_segment(document, app)?)?;
    append(&deck, &stage_group(document, app)?)?;
    append(&deck, &runtime_group(document)?)?;
    let rail = element(document, "div", "studio-tier studio-tier-secondary")?;
    append(&rail, &simulate_group(document, app)?)?;
    append(&rail, &overlay_switches(document, app)?)?;
    append(&rail, &sound_control(document, app)?)?;
    append(&rail, &speech_switches(document, app)?)?;
    append(&rail, &plate_timer(document, app)?)?;
    append(&bar, &deck)?;
    append(&bar, &rail)?;
    Ok(bar)
}
