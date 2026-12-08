//! The page's settings panel (bottom right): collapsible sections of labelled sliders, toggles,
//! choices and buttons. A change only raises a flag (a button press its own); the app reads the
//! values on its next frame, so the listeners never borrow the app.
use std::cell::Cell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{
    Document, Element, HtmlButtonElement, HtmlElement, HtmlInputElement, HtmlOptionElement,
    HtmlSelectElement,
};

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

/// One choice from a list.
pub struct Choice {
    select: HtmlSelectElement,
}

impl Choice {
    /// The chosen option's key.
    pub fn value(&self) -> String {
        self.select.value()
    }

    pub fn set(&self, key: &str) {
        self.select.set_value(key);
    }
}

/// One button and whether it was pressed since the last look.
#[derive(Clone)]
pub struct Button {
    element: HtmlButtonElement,
    pressed: Rc<Cell<bool>>,
}

impl Button {
    pub fn take_pressed(&self) -> bool {
        self.pressed.replace(false)
    }

    pub fn set_label(&self, label: &str) {
        self.element.set_text_content(Some(label));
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
        let root = element(document, "div", "controls bt-panel")?;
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

    /// A choice of `options` (key and label), showing `chosen`.
    pub fn choice(
        &mut self,
        section: &Element,
        label: &str,
        options: &[(&str, &str)],
        chosen: &str,
    ) -> Option<Choice> {
        let row = self.row(section, label)?;
        let select: HtmlSelectElement = self
            .document
            .create_element("select")
            .ok()?
            .dyn_into()
            .ok()?;
        select.set_class_name("bt-select");
        for (key, text) in options {
            let option = HtmlOptionElement::new_with_text_and_value(text, key).ok()?;
            select.append_child(&option).ok()?;
        }
        select.set_value(chosen);
        row.append_child(&select).ok()?;
        let changed = Rc::clone(&self.changed);
        self.listen(&select, "change", move || changed.set(true))?;
        Some(Choice { select })
    }

    /// A button reading `label`.
    pub fn button(&mut self, section: &Element, label: &str) -> Option<Button> {
        let button: HtmlButtonElement = self
            .document
            .create_element("button")
            .ok()?
            .dyn_into()
            .ok()?;
        button.set_type("button");
        button.set_text_content(Some(label));
        button.set_class_name("control-button bt-button");
        section.append_child(&button).ok()?;
        let pressed = Rc::new(Cell::new(false));
        let flag = Rc::clone(&pressed);
        self.listen(&button, "click", move || flag.set(true))?;
        Some(Button {
            element: button,
            pressed,
        })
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
        input: &web_sys::EventTarget,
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
