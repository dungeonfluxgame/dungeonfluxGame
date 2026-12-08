//! The page's text: the overlay panel (level, splats, frame rate, turn, battle state, reload count,
//! script and reload errors in red, keys, level picker), the battle feed panel, a name and
//! hit-point label over each token, and a full-page message when the battlefield cannot be shown.
//! Text is set as text, never as markup.
use std::collections::BTreeMap;

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{Document, HtmlElement, HtmlOptionElement, HtmlSelectElement};

use crate::camera::CameraFrame;
use crate::wire::{BattleView, CombatantView, LevelEntry, Side};

/// Labels float this far above a token's square, in metres.
const LABEL_LIFT_M: f32 = 1.1;

/// A new `tag` element with `class`, not yet on the page.
pub(crate) fn element(document: &Document, tag: &str, class: &str) -> Option<HtmlElement> {
    let created = document.create_element(tag).ok()?;
    created.set_class_name(class);
    created.dyn_into().ok()
}

/// Shows `text` over the whole page (no WebGPU, a failed load).
pub fn show_message(document: &Document, text: &str) {
    let Some(message) = element(document, "div", "message") else {
        return;
    };
    message.set_text_content(Some(text));
    if let Some(body) = document.body() {
        // Nothing more can be shown when the body refuses the node.
        let _ = body.append_child(&message);
    }
}

/// The panel and the token labels.
pub struct Hud {
    document: Document,
    title: HtmlElement,
    stats: HtmlElement,
    turn: HtmlElement,
    status: HtmlElement,
    problems: HtmlElement,
    keys: HtmlElement,
    /// The inspect mode's square, empty while it is off.
    inspect: HtmlElement,
    feed: HtmlElement,
    /// The warning that data files failed to load, empty while none does.
    badge: HtmlElement,
    /// A label per combatant id.
    labels: BTreeMap<String, HtmlElement>,
    /// The level picker's change listener, kept for as long as the picker is on the page.
    _picker_listener: Closure<dyn FnMut()>,
}

impl Hud {
    /// Builds the panel for `levels` with `current` picked; picking another level reloads the page
    /// with `?level=<id>`.
    pub fn new(document: &Document, levels: &[LevelEntry], current: &LevelEntry) -> Option<Self> {
        let panel = element(document, "div", "hud")?;
        let title = element(document, "div", "hud-title")?;
        let stats = element(document, "div", "hud-line")?;
        let turn = element(document, "div", "hud-line")?;
        let status = element(document, "div", "hud-line")?;
        let problems = element(document, "div", "hud-problems")?;
        let keys = element(document, "div", "hud-line hud-keys")?;
        let inspect = element(document, "div", "hud-line hud-inspect")?;
        let feed = element(document, "div", "feed")?;
        let badge = element(document, "div", "badge")?;
        let picker: HtmlSelectElement = document.create_element("select").ok()?.dyn_into().ok()?;
        for level in levels {
            let option: HtmlOptionElement =
                document.create_element("option").ok()?.dyn_into().ok()?;
            option.set_value(&level.id);
            option.set_text(&format!("{} ({})", level.name, level.creator));
            option.set_selected(level.id == current.id);
            picker.append_child(&option).ok()?;
        }
        let chosen = picker.clone();
        let listener = Closure::<dyn FnMut()>::new(move || {
            if let Some(window) = web_sys::window() {
                // A refused navigation leaves the current level showing.
                let _ = window
                    .location()
                    .set_search(&format!("level={}", chosen.value()));
            }
        });
        picker
            .add_event_listener_with_callback("change", listener.as_ref().unchecked_ref())
            .ok()?;
        for part in [
            &title, &badge, &stats, &turn, &status, &problems, &inspect, &keys,
        ] {
            panel.append_child(part).ok()?;
        }
        panel.append_child(&picker).ok()?;
        document.body()?.append_child(&panel).ok()?;
        document.body()?.append_child(&feed).ok()?;
        title.set_text_content(Some(&format!("{} by {}", current.name, current.creator)));
        Some(Self {
            document: document.clone(),
            title,
            stats,
            turn,
            status,
            problems,
            keys,
            inspect,
            feed,
            badge,
            labels: BTreeMap::new(),
            _picker_listener: listener,
        })
    }

    /// The splats on the GPU out of the level's total, and the frame rate.
    pub fn set_stats(&self, resident: u32, total: u64, frames_per_second: f32) {
        self.stats.set_text_content(Some(&format!(
            "{resident} of {total} splats - {frames_per_second:.0} fps"
        )));
    }

    /// Shows the keys, with whether the roof cutaway is on.
    pub fn set_cutaway(&self, on: bool) {
        let state = if on { "on" } else { "off" };
        self.keys.set_text_content(Some(&format!(
            "C roof cutaway: {state} - G walls and climbs - I inspect a square - T tilt-shift - \
             K grade - M motion blur - V follow - Home whole battle - Tab next - \
             1-9 by initiative - F performance - \
             Alt+1/3/0 lock 24/30/off fps - P pause - N next turn - R restart - drag orbit \
             (Shift keeps the follow), right-drag pan, wheel zoom"
        )));
    }

    /// Shows the inspect mode's `text` (nothing while it is off).
    pub fn set_inspect(&self, text: Option<&str>) {
        self.inspect.set_text_content(text);
    }

    /// Shows a load problem in the panel title.
    pub fn set_problem(&self, text: &str) {
        self.title.set_text_content(Some(text));
    }

    /// Shows `battle`: a label per combatant (made, updated or removed), the turn and state
    /// lines, the errors and the feed.
    pub fn set_battle(&mut self, battle: &BattleView) {
        self.labels.retain(|id, label| {
            let kept = battle
                .combatants
                .iter()
                .any(|combatant| &combatant.id == id);
            if !kept {
                label.remove();
            }
            kept
        });
        for combatant in &battle.combatants {
            let Some(label) = self.label(&combatant.id) else {
                continue;
            };
            let mut classes = format!("token-label {}", combatant.side.key());
            if battle.active.as_ref() == Some(&combatant.id) {
                classes.push_str(" active");
            }
            label.set_class_name(&classes);
            label.set_text_content(Some(&label_text(combatant)));
        }
        let grid = &battle.grid;
        let active = battle
            .active
            .as_ref()
            .and_then(|id| {
                battle
                    .combatants
                    .iter()
                    .find(|combatant| &combatant.id == id)
            })
            .map_or("nobody", |combatant| combatant.name.as_str());
        self.turn.set_text_content(Some(&format!(
            "Round {} - {}'s turn - grid {}x{} ({})",
            battle.round,
            active,
            grid.cols,
            grid.rows,
            grid.source.key()
        )));
        let outcome = match (&battle.winner, &battle.reason) {
            (Some(winner), Some(reason)) => format!(" - {winner} win ({reason})"),
            (Some(winner), None) => format!(" - {winner} win"),
            _ => String::new(),
        };
        let pace = if battle.paused {
            "paused".to_owned()
        } else {
            format!("a tick every {:.1} s", f64::from(battle.tick_ms) / 1000.0)
        };
        self.status.set_text_content(Some(&format!(
            "Battle {}{outcome} - {pace} - scripts reloaded {} times",
            battle.phase, battle.reload.count
        )));
        let mut problems: Vec<String> = Vec::new();
        if let Some(error) = &battle.script_error {
            problems.push(format!("Script error: {error}"));
        }
        if let Some(error) = &battle.reload.error {
            problems.push(format!("Reload error: {error}"));
        }
        for unreadable in &battle.unreadable {
            problems.push(format!("Not drawn: {unreadable}"));
        }
        self.problems.set_text_content(Some(&problems.join("\n")));
        let failed: Vec<&str> = battle
            .data_failures
            .iter()
            .map(|failure| failure.file.as_str())
            .collect();
        let warning = match failed.as_slice() {
            [] => String::new(),
            [file] => format!("Data file {file} failed to load"),
            files => format!(
                "{} data files failed to load: {}",
                files.len(),
                files.join(", ")
            ),
        };
        self.badge.set_text_content(Some(&warning));
        let errors: Vec<String> = battle
            .data_failures
            .iter()
            .map(|failure| format!("{}: {}", failure.file, failure.error))
            .collect();
        // A refused title only loses the hover text.
        let _ = self.badge.set_attribute("title", &errors.join("\n"));
        self.feed.set_text_content(None);
        for line in &battle.feed {
            if let Some(row) = element(&self.document, "div", &format!("feed-line {}", line.kind)) {
                row.set_text_content(Some(&line.text));
                // A refused line leaves the feed a line short.
                let _ = self.feed.append_child(&row);
            }
        }
    }

    /// Shows a problem reading the battle (the host unreachable) until the next battle shown.
    pub fn show_connection_problem(&self, problem: &str) {
        self.problems.set_text_content(Some(problem));
    }

    /// The label of combatant `id`, made and put on the page when it has none yet.
    fn label(&mut self, id: &str) -> Option<HtmlElement> {
        if let Some(label) = self.labels.get(id) {
            return Some(label.clone());
        }
        let label = element(&self.document, "div", "token-label")?;
        self.document.body()?.append_child(&label).ok()?;
        self.labels.insert(id.to_owned(), label.clone());
        Some(label)
    }

    /// Moves each label over its token, `anchors` giving each combatant's point in metres, for
    /// `frame` on a page `css_width` by `css_height`.
    pub fn place_labels(
        &self,
        frame: &CameraFrame,
        css_width: f32,
        css_height: f32,
        anchors: &BTreeMap<String, [f32; 3]>,
    ) {
        for (id, label) in &self.labels {
            let style = label.style();
            let anchor = anchors.get(id).map(|&[x, y, z]| [x, y + LABEL_LIFT_M, z]);
            // A style the element refuses leaves the label where it was.
            match anchor.and_then(|anchor| frame.project(anchor, css_width, css_height)) {
                Some([x, y]) => {
                    let _ = style.set_property("display", "block");
                    let _ = style.set_property("left", &format!("{x:.1}px"));
                    let _ = style.set_property("top", &format!("{y:.1}px"));
                }
                None => {
                    let _ = style.set_property("display", "none");
                }
            }
        }
    }
}

/// A token's label: name, hit points, temporary hit points, death saves and conditions.
fn label_text(combatant: &CombatantView) -> String {
    // A hero's kind is its class (the rules' `Combatant.kind`).
    let class = match combatant.side {
        Side::Heroes => format!(" ({})", combatant.kind),
        Side::Enemies => String::new(),
    };
    let mut text = format!(
        "{}{class} {}/{}",
        combatant.name, combatant.hit_points, combatant.maximum
    );
    if combatant.temporary > 0 {
        text.push_str(&format!(" +{}", combatant.temporary));
    }
    if let Some((successes, failures)) = combatant.death_saves {
        text.push_str(&format!(" saves {successes}/{failures}"));
    }
    if !combatant.conditions.is_empty() {
        text.push_str(&format!(" ({})", combatant.conditions.join(", ")));
    }
    text
}

/// Elements the hud made are removed with it.
impl Drop for Hud {
    fn drop(&mut self) {
        for label in self.labels.values() {
            label.remove();
        }
        self.feed.remove();
    }
}
