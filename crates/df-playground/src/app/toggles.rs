//! Studio runtime controls: the live runtime toggles drawer (`/dev/playground/toggles`,
//! `/dev/playground/toggles/set`) and on-demand roleplay Lua hot-reload
//! (`/dev/roleplay/lua/reload`).
//!
//! All buttons use canonical `view::kit` primitives and route clicks through `app.rs`'s single
//! `[data-action]` delegation (`events.rs`) with zero `.forget()` closures.

use std::cell::RefCell;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Document, Element};

use crate::dom::{append, document, element, js_message, text_element};
use crate::net::{NetError, fetch_text, post_json};
use crate::page_log;
use crate::path::{DEV_LUA_RELOAD, DEV_TOGGLES, DEV_TOGGLES_SET};
use crate::timeline::ErrorSource;
use crate::view::kit::{kit_badge, kit_button, kit_notice, kit_section_header, kit_toggle_box};

/// Preferred category display order; any custom categories appear alphabetically afterward.
const CATEGORY_ORDER: [&str; 7] = [
    "playground",
    "audio",
    "visuals",
    "narration",
    "roleplay",
    "world_experience",
    "tabletop",
];

/// Acronyms kept uppercase when turning snake/dot toggle keys into human-readable labels.
const UPPERCASE_WORDS: [&str; 16] = [
    "ai", "fps", "gm", "hud", "llm", "npc", "qr", "rpc", "sam", "sfx", "srd", "stt", "tts", "tv",
    "ui", "ws",
];

/// Maximum characters shown inline in `.studio-lua-status` (full text goes in `title`).
const MAX_STATUS_CHARS: usize = 48;

#[derive(Debug, Clone, Deserialize)]
struct RuntimeToggle {
    key: String,
    enabled: bool,
    #[serde(default)]
    category: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    built_in: bool,
}

#[derive(Debug, Deserialize)]
struct ToggleListReply {
    toggles: Vec<RuntimeToggle>,
}

#[derive(Debug, Deserialize)]
struct ToggleSetReply {
    toggle: RuntimeToggle,
}

#[derive(Debug, Serialize)]
struct ToggleSetRequest<'a> {
    key: &'a str,
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct LuaReloadReply {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    last_reload_ok: bool,
    #[serde(default)]
    reload_count: u64,
    #[serde(default)]
    last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusTone {
    Ok,
    Error,
    Busy,
}

impl StatusTone {
    fn attr(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
            Self::Busy => "busy",
        }
    }
}

#[derive(Debug, Clone)]
struct LiveStatus {
    text: String,
    title: Option<String>,
    tone: StatusTone,
}

struct TogglesState {
    open: bool,
    loading: bool,
    toggles: Vec<RuntimeToggle>,
    error: Option<String>,
    status: Option<LiveStatus>,
}

impl TogglesState {
    const fn new() -> Self {
        Self {
            open: false,
            loading: false,
            toggles: Vec::new(),
            error: None,
            status: None,
        }
    }
}

thread_local! {
    static STATE: RefCell<TogglesState> = const { RefCell::new(TogglesState::new()) };
}

/// Whether the runtime toggles drawer is currently open.
pub fn is_drawer_open() -> bool {
    STATE.with(|state| state.borrow().open)
}

/// Applies the latest Lua / runtime toggle feedback to a `.studio-lua-status` element.
pub fn apply_lua_status(element: &Element) -> Result<(), JsValue> {
    let status = STATE.with(|state| state.borrow().status.clone());
    match status {
        Some(status) => {
            element.set_text_content(Some(&status.text));
            element.set_attribute("data-state", status.tone.attr())?;
            match status.title.as_deref() {
                Some(title) => element.set_attribute("title", title)?,
                None => element.remove_attribute("title")?,
            }
        }
        None => {
            element.set_text_content(Some(""));
            element.remove_attribute("data-state")?;
            element.remove_attribute("title")?;
        }
    }
    Ok(())
}

/// Opens or closes the Runtime Toggles drawer directly after `header.studio-bar`, fetching fresh
/// toggle state from the dev host whenever it opens.
pub fn toggle_drawer() {
    let opening = STATE.with(|cell| {
        let mut state = cell.borrow_mut();
        state.open = !state.open;
        if state.open {
            state.loading = true;
            state.error = None;
        }
        state.open
    });
    sync_drawer_button(opening);
    render_drawer();
    if opening {
        spawn_local(fetch_toggles());
    }
}

/// Re-fetches the dev host's runtime toggles while the drawer is open.
pub fn refresh_toggles() {
    STATE.with(|cell| {
        let mut state = cell.borrow_mut();
        state.loading = true;
        state.error = None;
    });
    render_drawer();
    spawn_local(fetch_toggles());
}

/// Flips the runtime toggle `key` via `POST /dev/playground/toggles/set`, updating the cached
/// toggle list and re-rendering the drawer cleanly (or displaying an inline error notice).
pub fn flip_runtime_toggle(key: &str) {
    let next_enabled = STATE.with(|cell| {
        cell.borrow()
            .toggles
            .iter()
            .find(|toggle| toggle.key == key)
            .map(|toggle| !toggle.enabled)
    });
    let Some(next_enabled) = next_enabled else {
        return;
    };
    let key_owned = key.to_owned();
    STATE.with(|cell| {
        cell.borrow_mut().error = None;
    });
    spawn_local(async move {
        let payload = match serde_json::to_string(&ToggleSetRequest {
            key: &key_owned,
            enabled: next_enabled,
        }) {
            Ok(json) => json,
            Err(error) => {
                set_drawer_error(format!("Could not encode toggle request: {error}"));
                return;
            }
        };
        match post_json(DEV_TOGGLES_SET, &payload).await {
            Ok(body) => match serde_json::from_str::<ToggleSetReply>(&body) {
                Ok(reply) => {
                    let updated = reply.toggle;
                    let short = toggle_label(&updated.category, &updated.key);
                    let state_word = if updated.enabled { "on" } else { "off" };
                    let feedback = format!("{short}: {state_word}");
                    let full_title = format!("{} = {state_word}", updated.key);
                    STATE.with(|cell| {
                        let mut state = cell.borrow_mut();
                        if let Some(slot) = state
                            .toggles
                            .iter_mut()
                            .find(|item| item.key == updated.key)
                        {
                            *slot = updated;
                        } else {
                            state.toggles.push(updated);
                        }
                        state.error = None;
                    });
                    set_live_status(LiveStatus {
                        text: truncate_status(&feedback),
                        title: Some(full_title),
                        tone: StatusTone::Ok,
                    });
                    render_drawer();
                }
                Err(error) => {
                    set_drawer_error(format!("Invalid toggle response from host: {error}"));
                }
            },
            Err(error) => {
                let message = format!(
                    "Failed to update '{key_owned}': {}",
                    concise_net_error(&error)
                );
                page_log::note_error(ErrorSource::Net, &error.to_string());
                set_drawer_error(message);
                set_live_status(LiveStatus {
                    text: truncate_status(&format!("Toggle err: {key_owned}")),
                    title: Some(error.to_string()),
                    tone: StatusTone::Error,
                });
            }
        }
    });
}

/// Triggers `POST /dev/roleplay/lua/reload` and writes concise feedback into `.studio-lua-status`.
pub fn reload_lua() {
    set_live_status(LiveStatus {
        text: "Reloading Lua\u{2026}".to_owned(),
        title: None,
        tone: StatusTone::Busy,
    });
    spawn_local(async {
        match post_json(DEV_LUA_RELOAD, "{}").await {
            Ok(body) => match serde_json::from_str::<LuaReloadReply>(&body) {
                Ok(reply) => {
                    let status = if !reply.enabled {
                        LiveStatus {
                            text: "Lua disabled".to_owned(),
                            title: Some("Roleplay Lua engine is disabled on this host.".to_owned()),
                            tone: StatusTone::Busy,
                        }
                    } else if reply.last_reload_ok {
                        LiveStatus {
                            text: format!("Lua #{} OK", reply.reload_count),
                            title: Some(format!(
                                "Roleplay Lua reload #{} succeeded.",
                                reply.reload_count
                            )),
                            tone: StatusTone::Ok,
                        }
                    } else {
                        let detail = reply
                            .last_error
                            .as_deref()
                            .map(str::trim)
                            .filter(|msg| !msg.is_empty())
                            .unwrap_or("reload failed");
                        let first_line = detail.lines().next().unwrap_or(detail);
                        LiveStatus {
                            text: truncate_status(&format!("Lua err: {first_line}")),
                            title: Some(detail.to_owned()),
                            tone: StatusTone::Error,
                        }
                    };
                    set_live_status(status);
                }
                Err(error) => {
                    let full = format!("Invalid Lua reload response: {error}");
                    page_log::note_error(ErrorSource::Net, &full);
                    set_live_status(LiveStatus {
                        text: truncate_status(&format!("Lua err: {error}")),
                        title: Some(full),
                        tone: StatusTone::Error,
                    });
                }
            },
            Err(error) => {
                page_log::note_error(ErrorSource::Net, &error.to_string());
                set_live_status(LiveStatus {
                    text: truncate_status(&format!("Lua err: {}", concise_net_error(&error))),
                    title: Some(error.to_string()),
                    tone: StatusTone::Error,
                });
            }
        }
    });
}

async fn fetch_toggles() {
    match fetch_text(DEV_TOGGLES).await {
        Ok(body) => match serde_json::from_str::<ToggleListReply>(&body) {
            Ok(reply) => {
                STATE.with(|cell| {
                    let mut state = cell.borrow_mut();
                    state.toggles = reply.toggles;
                    state.loading = false;
                    state.error = None;
                });
                render_drawer();
            }
            Err(error) => {
                let message = format!("Could not read runtime toggles: {error}");
                page_log::note_error(ErrorSource::Net, &message);
                STATE.with(|cell| {
                    let mut state = cell.borrow_mut();
                    state.loading = false;
                    state.error = Some(message);
                });
                render_drawer();
            }
        },
        Err(error) => {
            let message = format!(
                "Could not load runtime toggles: {}",
                concise_net_error(&error)
            );
            page_log::note_error(ErrorSource::Net, &error.to_string());
            STATE.with(|cell| {
                let mut state = cell.borrow_mut();
                state.loading = false;
                state.error = Some(message);
            });
            render_drawer();
        }
    }
}

fn set_drawer_error(message: String) {
    STATE.with(|cell| {
        cell.borrow_mut().error = Some(message);
    });
    render_drawer();
}

fn set_live_status(status: LiveStatus) {
    STATE.with(|cell| {
        cell.borrow_mut().status = Some(status);
    });
    sync_lua_status();
}

fn sync_lua_status() {
    let Ok(document) = document() else {
        return;
    };
    if let Ok(Some(span)) = document.query_selector(".studio-lua-status")
        && let Err(error) = apply_lua_status(&span)
    {
        page_log::note_error(ErrorSource::Draw, &js_message(&error));
    }
}

fn sync_drawer_button(open: bool) {
    let Ok(document) = document() else {
        return;
    };
    let pressed = if open { "true" } else { "false" };
    if let Ok(Some(button)) = document.query_selector("[data-action=\"toggles:drawer\"]")
        && let Err(error) = button.set_attribute("aria-pressed", pressed)
    {
        page_log::note_error(ErrorSource::Draw, &js_message(&error));
    }
}

fn render_drawer() {
    let Ok(document) = document() else {
        return;
    };
    let open = STATE.with(|cell| cell.borrow().open);
    let existing = document
        .query_selector(".studio-toggles-drawer")
        .ok()
        .flatten();
    if !open {
        if let Some(drawer) = existing {
            drawer.remove();
        }
        return;
    }
    let built = match build_drawer(&document) {
        Ok(drawer) => drawer,
        Err(error) => {
            page_log::note_error(ErrorSource::Draw, &js_message(&error));
            return;
        }
    };
    if let Some(previous) = existing {
        if let Err(error) = previous.replace_with_with_node_1(&built) {
            page_log::note_error(ErrorSource::Draw, &js_message(&error));
        }
        return;
    }
    let Ok(Some(bar)) = document.query_selector("header.studio-bar") else {
        return;
    };
    if let Some(parent) = bar.parent_node() {
        let next = bar.next_sibling();
        if let Err(error) = parent.insert_before(&built, next.as_ref()) {
            page_log::note_error(ErrorSource::Draw, &js_message(&error));
        }
    }
}

fn build_drawer(document: &Document) -> Result<Element, JsValue> {
    let (loading, toggles, error) = STATE.with(|cell| {
        let state = cell.borrow();
        (state.loading, state.toggles.clone(), state.error.clone())
    });

    let drawer = element(document, "section", "studio-toggles-drawer")?;
    drawer.set_attribute("aria-label", "Runtime toggles")?;

    let caption = if loading && toggles.is_empty() {
        "Loading runtime toggles\u{2026}".to_owned()
    } else {
        let active = toggles.iter().filter(|toggle| toggle.enabled).count();
        format!("{active}/{} enabled", toggles.len())
    };

    let head = element(document, "div", "studio-toggles-head")?;
    append(
        &head,
        &kit_section_header(
            document,
            "studio-toggles-header",
            "studio-toggles-title",
            "Runtime Toggles",
            "studio-toggles-caption",
            Some(&caption),
        )?,
    )?;

    let actions = element(document, "div", "studio-toggles-actions")?;
    append(
        &actions,
        &kit_button(
            document,
            "studio-action studio-toggles-refresh",
            if loading {
                "Refreshing\u{2026}"
            } else {
                "Refresh"
            },
            Some("toggles:refresh"),
            loading,
        )?,
    )?;
    append(
        &actions,
        &kit_button(
            document,
            "studio-toggles-close",
            "Close",
            Some("toggles:drawer"),
            false,
        )?,
    )?;
    append(&head, &actions)?;
    append(&drawer, &head)?;

    if let Some(message) = error.as_deref() {
        append(
            &drawer,
            &kit_notice(document, "studio-toggles-error", "alert", None, message)?,
        )?;
    }

    if toggles.is_empty() {
        if loading {
            append(
                &drawer,
                &kit_notice(
                    document,
                    "studio-toggles-empty",
                    "status",
                    None,
                    "Fetching runtime toggles from the dev host\u{2026}",
                )?,
            )?;
        } else if error.is_none() {
            append(
                &drawer,
                &kit_notice(
                    document,
                    "studio-toggles-empty",
                    "status",
                    None,
                    "No runtime toggles registered on this host.",
                )?,
            )?;
        }
        return Ok(drawer);
    }

    let grid = element(document, "div", "studio-toggles-grid")?;
    for (category, items) in grouped_toggles(&toggles) {
        let cat_title = humanize_words(&category);
        let active = items.iter().filter(|toggle| toggle.enabled).count();
        let cat = element(document, "div", "studio-toggles-cat")?;
        cat.set_attribute("role", "group")?;
        cat.set_attribute("aria-label", &cat_title)?;
        cat.set_attribute("data-active", if active > 0 { "true" } else { "false" })?;
        let cat_head = element(document, "div", "studio-toggles-cat-head")?;
        append(
            &cat_head,
            &text_element(document, "h3", "studio-toggles-cat-title", &cat_title)?,
        )?;
        append(
            &cat_head,
            &kit_badge(
                document,
                "studio-toggles-cat-count",
                &format!("{active} of {} on", items.len()),
            )?,
        )?;
        append(&cat, &cat_head)?;

        let list = element(document, "div", "studio-toggles-list")?;
        for toggle in items {
            append(&list, &toggle_item(document, toggle)?)?;
        }
        append(&cat, &list)?;
        append(&grid, &cat)?;
    }
    append(&drawer, &grid)?;
    Ok(drawer)
}

/// One runtime toggle's button: its lamp (drawn by the style sheet), its name, what it does when
/// the host gave a description, and its key, marked when it is a custom toggle. The full text
/// stays in the tooltip too.
fn toggle_item(document: &Document, toggle: &RuntimeToggle) -> Result<Element, JsValue> {
    let action = format!("runtime-toggle:{}", toggle.key);
    let button = kit_toggle_box(
        document,
        "studio-toggle-item",
        "studio-toggle-item",
        toggle.enabled,
        Some(&action),
    )?;
    button.set_attribute("title", &toggle_tooltip(toggle))?;
    append(
        &button,
        &text_element(
            document,
            "span",
            "studio-toggle-name",
            &toggle_label(&toggle.category, &toggle.key),
        )?,
    )?;
    let description = toggle.description.trim();
    if !description.is_empty() {
        append(
            &button,
            &text_element(document, "span", "studio-toggle-desc", description)?,
        )?;
    }
    let meta = text_element(document, "span", "studio-toggle-meta", &toggle.key)?;
    if !toggle.built_in {
        append(&meta, &kit_badge(document, "studio-toggle-tag", "custom")?)?;
    }
    append(&button, &meta)?;
    Ok(button)
}

fn grouped_toggles(toggles: &[RuntimeToggle]) -> Vec<(String, Vec<&RuntimeToggle>)> {
    let mut by_category: BTreeMap<String, Vec<&RuntimeToggle>> = BTreeMap::new();
    for toggle in toggles {
        let cat = normalized_category(&toggle.category);
        by_category.entry(cat).or_default().push(toggle);
    }
    for items in by_category.values_mut() {
        items.sort_by(|left, right| left.key.cmp(&right.key));
    }

    let mut ordered = Vec::with_capacity(by_category.len());
    for known in CATEGORY_ORDER {
        if let Some(items) = by_category.remove(known) {
            ordered.push((known.to_owned(), items));
        }
    }
    for (custom, items) in by_category {
        ordered.push((custom, items));
    }
    ordered
}

fn normalized_category(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        "custom".to_owned()
    } else {
        trimmed
    }
}

fn toggle_label(category: &str, key: &str) -> String {
    let trimmed_cat = category.trim();
    let stripped = if !trimmed_cat.is_empty() {
        key.strip_prefix(trimmed_cat)
            .and_then(|rest| rest.strip_prefix('.').or_else(|| rest.strip_prefix('_')))
            .unwrap_or(key)
    } else {
        key
    };
    let label = humanize_words(stripped);
    if label.is_empty() {
        key.to_owned()
    } else {
        label
    }
}

fn toggle_tooltip(toggle: &RuntimeToggle) -> String {
    let description = toggle.description.trim();
    let origin = if toggle.built_in {
        ""
    } else {
        " \u{b7} custom"
    };
    if description.is_empty() {
        format!("{}{origin}", toggle.key)
    } else {
        format!("{description} ({}{origin})", toggle.key)
    }
}

fn humanize_words(raw: &str) -> String {
    raw.split(['.', '_', '-', '/'])
        .filter(|part| !part.is_empty())
        .map(|word| {
            let lower = word.to_ascii_lowercase();
            if UPPERCASE_WORDS.contains(&lower.as_str()) {
                return word.to_ascii_uppercase();
            }
            let mut chars = lower.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn truncate_status(text: &str) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(MAX_STATUS_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}\u{2026}")
    } else {
        head
    }
}

fn concise_net_error(error: &NetError) -> String {
    match error {
        NetError::Status { status, body, .. } => {
            let trimmed = body.trim();
            if trimmed.is_empty() {
                format!("HTTP {status}")
            } else {
                let line = trimmed.lines().next().unwrap_or(trimmed);
                format!("HTTP {status}: {line}")
            }
        }
        other => other.to_string(),
    }
}
