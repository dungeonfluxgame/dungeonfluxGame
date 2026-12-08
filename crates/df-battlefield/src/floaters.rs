//! Floating numbers over the battlefield: each blow's damage, each heal and each miss rises from
//! its combatant when the blow lands (`beats`), large enough to read across a room, coloured by
//! the blow's family, and fades. They are page elements over the canvas, placed each frame where
//! the camera sees their point; their look is the page's `.bf-float` styles.
use wasm_bindgen::JsCast;
use web_sys::{Document, HtmlElement};

use crate::beats::{Number, NumberKind};
use crate::camera::CameraFrame;

/// How long a number shows, in milliseconds (its fade is the page's `bf-float` animation, which
/// lasts as long).
const SHOW_MS: f64 = 1500.0;
/// How far a number rises over its life, in metres.
const RISE_M: f32 = 0.9;
/// The most numbers shown at once; the oldest goes first.
const MOST_SHOWN: usize = 24;

struct Shown {
    element: HtmlElement,
    point: [f32; 3],
    started_ms: f64,
}

/// The numbers waiting for their time and those showing.
pub struct Floaters {
    document: Document,
    layer: HtmlElement,
    waiting: Vec<(f64, Number, Option<[f32; 3]>)>,
    shown: Vec<Shown>,
}

impl Floaters {
    /// A layer of numbers over the page's canvas; `None` when the page refuses it.
    pub fn new(document: &Document) -> Option<Self> {
        let layer: HtmlElement = document.create_element("div").ok()?.dyn_into().ok()?;
        layer.set_class_name("bf-floaters");
        layer.set_attribute("aria-hidden", "true").ok()?;
        document.body()?.append_child(&layer).ok()?;
        Some(Self {
            document: document.clone(),
            layer,
            waiting: Vec::new(),
            shown: Vec::new(),
        })
    }

    /// Shows `number` when the stage's clock reaches `at_ms`, glowing in `colour` (linear RGB).
    pub fn add(&mut self, at_ms: f64, number: Number, colour: Option<[f32; 3]>) {
        self.waiting.push((at_ms, number, colour));
    }

    /// Forgets every number (a restarted battle).
    pub fn clear(&mut self) {
        self.waiting.clear();
        for shown in self.shown.drain(..) {
            shown.element.remove();
        }
    }

    /// Starts the numbers due by `stage_ms`, places those showing as `camera` sees them on a page
    /// `css` wide and high, and removes those done.
    pub fn place(&mut self, camera: &CameraFrame, css: (f32, f32), stage_ms: f64) {
        let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|(at_ms, _, _)| *at_ms <= stage_ms);
        self.waiting = waiting;
        for (at_ms, number, colour) in due {
            if let Some(element) = self.element(&number, colour) {
                self.shown.push(Shown {
                    element,
                    point: number.point,
                    started_ms: at_ms.max(stage_ms - 50.0),
                });
            }
        }
        while self.shown.len() > MOST_SHOWN {
            self.shown.remove(0).element.remove();
        }
        self.shown.retain(|shown| {
            let age = stage_ms - shown.started_ms;
            if age >= SHOW_MS {
                shown.element.remove();
                return false;
            }
            let share = (age / SHOW_MS) as f32;
            let rise = RISE_M * (1.0 - (1.0 - share) * (1.0 - share));
            let point = [shown.point[0], shown.point[1] + rise, shown.point[2]];
            let style = shown.element.style();
            match camera.project(point, css.0, css.1) {
                Some([x, y]) => {
                    // A refused style leaves the number where it was.
                    let _ =
                        style.set_property("transform", &format!("translate({x:.1}px, {y:.1}px)"));
                    let _ = style.remove_property("visibility");
                }
                None => {
                    let _ = style.set_property("visibility", "hidden");
                }
            }
            true
        });
    }

    fn element(&self, number: &Number, colour: Option<[f32; 3]>) -> Option<HtmlElement> {
        let element: HtmlElement = self.document.create_element("div").ok()?.dyn_into().ok()?;
        let (kind, text) = match number.kind {
            NumberKind::Damage(amount) => ("damage", amount.to_string()),
            NumberKind::Heal(amount) => ("heal", format!("+{amount}")),
            NumberKind::Miss => ("miss", "Miss".to_owned()),
        };
        let critical = if number.critical { " critical" } else { "" };
        element.set_class_name(&format!("bf-float {kind}{critical}"));
        if number.critical {
            let label = self.document.create_element("span").ok()?;
            label.set_class_name("bf-float-label");
            label.set_text_content(Some("Critical"));
            element.append_child(&label).ok()?;
        }
        let value = self.document.create_element("span").ok()?;
        value.set_class_name("bf-float-value");
        value.set_text_content(Some(&text));
        element.append_child(&value).ok()?;
        if let Some(colour) = colour {
            let hottest = colour.iter().copied().fold(1e-3, f32::max);
            let [r, g, b] =
                colour.map(|channel| ((channel / hottest).clamp(0.0, 1.0) * 255.0) as u8);
            // A refused style keeps the default glow.
            let _ = element
                .style()
                .set_property("--bf-float-glow", &format!("rgb({r} {g} {b})"));
        }
        self.layer.append_child(&element).ok()?;
        Some(element)
    }
}
