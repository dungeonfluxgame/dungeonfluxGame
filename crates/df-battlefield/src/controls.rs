//! The page's settings panel (bottom right): collapsible sections of labelled sliders and
//! toggles. A change only raises a flag; the app reads the values on its next frame, so the
//! listeners never borrow the app.
use std::cell::Cell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{Document, Element, HtmlElement, HtmlInputElement};

use crate::hud::element;

/// One slider: its range control and the number shown beside it.
pub struct Slider {
    input: HtmlInputElement,
    shown: HtmlElement,
    decimals: usize,
}

impl Slider {
    pub fn value(&self) -> f32 {
        self.input.value_as_number() as f32
    }

    /// Shows `value` (after a key or the address changed it).
    pub fn set(&self, value: f32) {
        self.input.set_value_as_number(f64::from(value));
        self.show(value);
    }

    fn show(&self, value: f32) {
        self.shown
            .set_text_content(Some(&format!("{value:.*}", self.decimals)));
    }
}

/// One toggle.
pub struct Toggle {
    input: HtmlInputElement,
}

impl Toggle {
    pub fn on(&self) -> bool {
        self.input.checked()
    }

    pub fn set(&self, on: bool) {
        self.input.set_checked(on);
    }
}

/// The panel and whether a control changed since the last look.
pub struct ControlPanel {
    document: Document,
    root: HtmlElement,
    changed: Rc<Cell<bool>>,
    /// The controls' listeners, kept for as long as the panel is on the page.
    listeners: Vec<Closure<dyn FnMut()>>,
}

impl ControlPanel {
    pub fn new(document: &Document) -> Option<Self> {
        let root = element(document, "div", "controls")?;
        document.body()?.append_child(&root).ok()?;
        Some(Self {
            document: document.clone(),
            root,
            changed: Rc::new(Cell::new(false)),
            listeners: Vec::new(),
        })
    }

    /// Whether a control changed since the last call.
    pub fn take_changed(&self) -> bool {
        self.changed.replace(false)
    }

    /// A collapsed section titled `title`, for the controls added to it.
    pub fn section(&self, title: &str) -> Option<Element> {
        let section = self.document.create_element("details").ok()?;
        let summary = self.document.create_element("summary").ok()?;
        summary.set_text_content(Some(title));
        section.append_child(&summary).ok()?;
        self.root.append_child(&section).ok()?;
        Some(section)
    }

    /// A slider from `range.0` to `range.1` in steps of `range.2`, showing `decimals` places.
    pub fn slider(
        &mut self,
        section: &Element,
        label: &str,
        range: (f32, f32, f32),
        decimals: usize,
        value: f32,
    ) -> Option<Slider> {
        let row = self.row(section, label)?;
        let input = self.input("range")?;
        for (name, number) in [("min", range.0), ("max", range.1), ("step", range.2)] {
            input.set_attribute(name, &number.to_string()).ok()?;
        }
        let shown = element(&self.document, "span", "control-value")?;
        row.append_child(&input).ok()?;
        row.append_child(&shown).ok()?;
        let slider = Slider {
            input,
            shown,
            decimals,
        };
        slider.set(value);
        let (input, shown, changed) = (
            slider.input.clone(),
            slider.shown.clone(),
            Rc::clone(&self.changed),
        );
        self.listen(&slider.input, "input", move || {
            shown.set_text_content(Some(&format!("{:.*}", decimals, input.value_as_number())));
            changed.set(true);
        })?;
        Some(slider)
    }

    pub fn toggle(&mut self, section: &Element, label: &str, on: bool) -> Option<Toggle> {
        let row = self.row(section, label)?;
        let input = self.input("checkbox")?;
        input.set_checked(on);
        row.append_child(&input).ok()?;
        let changed = Rc::clone(&self.changed);
        self.listen(&input, "change", move || changed.set(true))?;
        Some(Toggle { input })
    }

    fn row(&self, section: &Element, label: &str) -> Option<HtmlElement> {
        let row = element(&self.document, "label", "control")?;
        let name = element(&self.document, "span", "control-name")?;
        name.set_text_content(Some(label));
        row.append_child(&name).ok()?;
        section.append_child(&row).ok()?;
        Some(row)
    }

    fn input(&self, kind: &str) -> Option<HtmlInputElement> {
        let input: HtmlInputElement = self
            .document
            .create_element("input")
            .ok()?
            .dyn_into()
            .ok()?;
        input.set_type(kind);
        Some(input)
    }

    fn listen(
        &mut self,
        input: &HtmlInputElement,
        kind: &str,
        handler: impl FnMut() + 'static,
    ) -> Option<()> {
        let listener = Closure::<dyn FnMut()>::new(handler);
        input
            .add_event_listener_with_callback(kind, listener.as_ref().unchecked_ref())
            .ok()?;
        self.listeners.push(listener);
        Some(())
    }
}

impl Drop for ControlPanel {
    fn drop(&mut self) {
        self.root.remove();
    }
}
