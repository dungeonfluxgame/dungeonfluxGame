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
const SHOW_MS: f64 = crate::beats::NUMBER_MS;
/// How far a number rises over its life, in metres.
const RISE_M: f32 = 0.55;
/// The most numbers shown at once; the oldest goes first.
const MOST_SHOWN: usize = 24;

struct Pending {
    contact_ms: f64,
    reveal_ms: f64,
    number: Number,
    colour: Option<[f32; 3]>,
}

struct Shown {
    target_id: Option<String>,
    element: HtmlElement,
    point: [f32; 3],
    started_ms: f64,
    lifetime_ms: f64,
    crowded: bool,
    damage: bool,
    size: [f32; 2],
    offset: Option<(f32, f32)>,
}

/// The numbers waiting for their time and those showing.
pub struct Floaters {
    document: Document,
    layer: HtmlElement,
    waiting: Vec<Pending>,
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

    /// Contact belongs to the cinematic clock. The roll and health bar
    /// run on the playback clock, including during a slow-motion hit.
    pub fn add(
        &mut self,
        contact_ms: f64,
        reveal_ms: f64,
        number: Number,
        colour: Option<[f32; 3]>,
    ) {
        // HP and the roll land at contact. Let the body break its stance
        // before labelling the outcome, including in a slowed death beat.
        let reaction = if matches!(number.kind, NumberKind::Down | NumberKind::Defeated) {
            320.
        } else {
            0.
        };
        self.waiting.push(Pending {
            contact_ms: contact_ms + reaction,
            reveal_ms,
            number,
            colour,
        });
    }

    /// Clear the previous group's text on the turn cut. Individual hits
    /// may still have an insert, and pending rolls retain their own timing.
    pub fn finish_group(&mut self) {
        self.shown.retain(|shown| {
            if shown.crowded {
                shown.element.remove();
            }
            !shown.crowded
        });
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
    pub fn place(
        &mut self,
        camera: &CameraFrame,
        css: (f32, f32),
        stage_ms: f64,
        play_ms: f64,
        occupied: &[[f32; 4]],
        reaction: impl Fn(&str) -> Option<([f32; 3], bool)>,
    ) {
        let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|event| event.contact_ms <= stage_ms && event.reveal_ms <= play_ms);
        self.waiting = waiting;
        for Pending { number, colour, .. } in due {
            if let Some(element) = self.element(&number, colour) {
                self.shown.push(Shown {
                    element,
                    target_id: number.target_id,
                    point: number.point,
                    started_ms: play_ms,
                    // Match the shorter solo HP fade. Invisible numbers
                    // must not reserve space over the next reaction.
                    lifetime_ms: if number.kind.is_damage()
                        && !number.critical
                        && number.recipient.is_none()
                    {
                        920.
                    } else {
                        SHOW_MS
                    },
                    crowded: number.recipient.is_some(),
                    damage: number.kind.is_damage(),
                    size: [0., 0.],
                    offset: None,
                });
            }
        }
        while self.shown.len() > MOST_SHOWN {
            self.shown.remove(0).element.remove();
        }
        let mut reserved = occupied.to_vec();
        // Read each new box once, before any positions change.
        for shown in &mut self.shown {
            if shown.size[0] == 0. {
                shown.size = [shown.element.offset_width(), shown.element.offset_height()]
                    .map(|n| n as f32 * 1.2 + 6.);
            }
        }
        self.shown.retain_mut(|shown| {
            let age = play_ms - shown.started_ms;
            if age >= shown.lifetime_ms {
                shown.element.remove();
                return false;
            }
            let share = (age / shown.lifetime_ms) as f32;
            let rise = RISE_M * (1.0 - (1.0 - share) * (1.0 - share));
            let mut point = shown.point;
            // Follow the same animated head through recoil, collapse
            // and the landing cut. Nearby bodies may share a square.
            if let Some((at, landing)) = shown.target_id.as_deref().and_then(&reaction) {
                // A solo hit has already been read in the preceding shot.
                // Keep blast recipients and newly arrived results legible.
                if landing && shown.damage && !shown.crowded && age >= 350. {
                    shown.element.remove();
                    return false;
                }
                point = at;
                point[1] += 0.10 + rise * 0.20;
            } else {
                point[1] += rise;
            }
            let style = shown.element.style();
            let slot = camera.project(point, css.0, css.1).and_then(|xy| {
                let rect = crate::beats::follow_number(
                    xy,
                    shown.size,
                    css,
                    shown.crowded,
                    &reserved,
                    shown.offset,
                )?;
                let dx = rect[0] + rect[2] * 0.5 - xy[0];
                let dy = rect[1] + rect[3] * 0.5 - xy[1];
                if shown.crowded && shown.offset != Some((dx, dy)) {
                    // A blast can displace one name by several rows. Run a
                    // fine leader back from its edge, leaving the body clear.
                    let gap = 0.5 * rect[2].hypot(rect[3]);
                    let span = (dx.hypot(dy) - gap - 8.).max(0.);
                    let _ = style.set_property("--trace-length", &format!("{span:.1}px"));
                    let _ = style.set_property(
                        "--trace-path",
                        &format!("rotate({:.4}rad) translateX({gap:.1}px)", (-dy).atan2(-dx)),
                    );
                }
                shown.offset = Some((dx, dy));
                Some(rect)
            });
            match slot {
                Some(rect) => {
                    reserved.push(rect);
                    let [l, t, w, h] = rect;
                    let (x, y) = (l + w * 0.5, t + h * 0.5);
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
            NumberKind::Damage(amount) => ("damage", format!("−{amount} HP")),
            NumberKind::Down => ("damage", "Down".to_owned()),
            NumberKind::Defeated => ("damage", "Defeated".to_owned()),
            NumberKind::Heal(amount) => ("heal", format!("+{amount} HP")),
            NumberKind::Graze(amount) => ("damage", format!("Graze −{amount} HP")),
            NumberKind::Miss => ("miss", "Miss".to_owned()),
        };
        let critical = if number.critical { " critical" } else { "" };
        element.set_class_name(&format!("bf-float {kind}{critical}"));
        if let Some(name) = &number.recipient {
            let _ = element.class_list().add_1("group-hit");
            let label = self.document.create_element("span").ok()?;
            label.set_class_name("bf-float-target");
            label.set_text_content(Some(name));
            element.append_child(&label).ok()?;
        } else if number.critical || kind == "heal" {
            let label = self.document.create_element("span").ok()?;
            label.set_class_name("bf-float-label");
            label.set_text_content(Some(if number.critical {
                "Critical"
            } else {
                "Healing"
            }));
            element.append_child(&label).ok()?;
        }
        let value = self.document.create_element("span").ok()?;
        value.set_class_name("bf-float-value");
        value.set_text_content(Some(if number.recipient.is_some() {
            text.trim_end_matches(" HP")
        } else {
            &text
        }));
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
