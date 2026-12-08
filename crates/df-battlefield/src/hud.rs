//! The page's text: the overlay panel (level, splats, frame rate, turn, level picker), a name and
//! hit-point label over each token, and a full-page message when the battlefield cannot be shown.
//! Text is set as text, never as markup.
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{Document, HtmlElement, HtmlOptionElement, HtmlSelectElement};

use crate::camera::CameraFrame;
use crate::wire::{BattleView, LevelEntry};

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
    keys: HtmlElement,
    labels: Vec<(u32, HtmlElement, [f32; 3])>,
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
        let keys = element(document, "div", "hud-line")?;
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
        for part in [&title, &stats, &turn, &keys] {
            panel.append_child(part).ok()?;
        }
        panel.append_child(&picker).ok()?;
        document.body()?.append_child(&panel).ok()?;
        title.set_text_content(Some(&format!("{} by {}", current.name, current.creator)));
        Some(Self {
            document: document.clone(),
            title,
            stats,
            turn,
            keys,
            labels: Vec::new(),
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
            "C roof cutaway: {state} - F performance - 1/3/0 lock 24/30/off fps - drag orbit, \n             right-drag pan, wheel zoom"
        )));
    }

    /// Shows a load problem in the panel title.
    pub fn set_problem(&self, text: &str) {
        self.title.set_text_content(Some(text));
    }

    /// Puts up a label per combatant of `battle` and the round and turn line.
    pub fn set_battle(&mut self, battle: &BattleView) {
        for (_, label, _) in self.labels.drain(..) {
            label.remove();
        }
        let grid = &battle.grid;
        for combatant in &battle.combatants {
            let mut classes = format!("token-label {}", combatant.side.key());
            if battle.active == Some(combatant.id) {
                classes.push_str(" active");
            }
            let Some(label) = element(&self.document, "div", &classes) else {
                continue;
            };
            label.set_text_content(Some(&format!(
                "{} {}/{}",
                combatant.name, combatant.hit_points, combatant.maximum
            )));
            let Some(body) = self.document.body() else {
                continue;
            };
            if body.append_child(&label).is_err() {
                continue;
            }
            let mut anchor = grid.square_centre_m(combatant.col, combatant.row);
            anchor[1] += LABEL_LIFT_M;
            self.labels.push((combatant.id, label, anchor));
        }
        let active = battle
            .active
            .and_then(|id| {
                battle
                    .combatants
                    .iter()
                    .find(|combatant| combatant.id == id)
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
    }

    /// Moves each label over its token for `frame` on a page `css_width` by `css_height`.
    pub fn place_labels(&self, frame: &CameraFrame, css_width: f32, css_height: f32) {
        for (_, label, anchor) in &self.labels {
            let style = label.style();
            // A style the element refuses leaves the label where it was.
            match frame.project(*anchor, css_width, css_height) {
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

/// Elements the hud made are removed with it.
impl Drop for Hud {
    fn drop(&mut self) {
        for (_, label, _) in &self.labels {
            label.remove();
        }
    }
}
