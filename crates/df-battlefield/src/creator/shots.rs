//! Two independently posed actors and a separate playback clock. Slowing
//! the travelling piece never changes battle timing or the user's solo rig.
use super::*;
use crate::projectiles::Flight;
use crate::vfx::Model;
use crate::vfx_play::ShotPreview;
use std::f32::consts::FRAC_PI_2;

const LAUNCH: f32 = 0.94;
const HIT: f32 = LAUNCH + ShotPreview::DURATION;
const END: f32 = HIT + 1.04;
const CHOICES: [&str; 3] = ["arrow", "bolt", "magic"];

pub(super) struct Demo {
    name: &'static str,
    time: f32,
    previous: f32,
    flight: Option<Flight>,
}

impl Demo {
    pub(super) fn new(name: &'static str) -> Self {
        Self {
            name,
            time: 0.0,
            previous: 0.0,
            flight: None,
        }
    }

    pub(super) fn advance(&mut self, dt: f32, slow: bool, repeat: bool) {
        if self.time >= END && repeat {
            *self = Self::new(self.name);
        }
        self.previous = self.time;
        let rate = if slow && (LAUNCH..HIT).contains(&self.time) {
            0.22
        } else {
            1.0
        };
        self.time = (self.time + rate * dt).min(END);
        if self.previous < LAUNCH && self.time > LAUNCH {
            self.time = LAUNCH;
        }
    }

    pub(super) fn pose(
        &self,
        shooter: bool,
    ) -> (&'static str, &'static str, f32, f32, Option<&'static str>) {
        let t = self.time;
        if !shooter {
            return if t >= HIT {
                (
                    "bram",
                    "hit_reaction",
                    ((t - HIT) * 1.45).min(1.45),
                    -FRAC_PI_2,
                    None,
                )
            } else {
                ("bram", "combat_idle", t, -FRAC_PI_2, None)
            };
        }
        // Clip phase and turn match the model manifest's release poses.
        let phase = |release: f32, last: f32| {
            if t < LAUNCH {
                t / LAUNCH * release
            } else {
                (release + (t - LAUNCH) * 1.12).min(last)
            }
        };
        match self.name {
            "arrow" => (
                "maren",
                "archery_shot",
                phase(1.40, 2.50),
                0.0,
                Some("shortbow"),
            ),
            "bolt" => (
                "maren",
                "preview_crossbow_shot",
                phase(1.53, 2.88),
                FRAC_PI_2,
                Some("light_crossbow"),
            ),
            _ => ("maren", "arcane_bolt", phase(0.983, 1.92), FRAC_PI_2, None),
        }
    }

    pub(super) fn sample(
        &mut self,
        source: &BodyRigFrame,
        target: &BodyRigFrame,
    ) -> Option<ShotPreview> {
        if self.time < LAUNCH || self.time >= HIT + 0.54 {
            return None;
        }
        let model = match self.name {
            "arrow" => Some(Model::Arrow),
            "bolt" => Some(Model::Quarrel),
            _ => None,
        };
        let flight = *self.flight.get_or_insert_with(|| {
            let mut from = if source.left_hand[0] > source.right_hand[0] {
                source.left_hand
            } else {
                source.right_hand
            };
            let mut to = target.chest;
            to[0] -= 0.13;
            if model.is_some() {
                from[0] += 0.078;
            }
            Flight {
                from,
                to,
                arc_m: match model {
                    Some(Model::Arrow) => 0.19,
                    Some(_) => 0.062,
                    None => 0.15,
                },
            }
        });
        Some(ShotPreview {
            model,
            flight,
            seconds: self.time - LAUNCH,
            previous: (self.previous - LAUNCH).max(0.0),
        })
    }
}

pub(super) fn bind(
    app: &Rc<RefCell<CreatorApp>>,
    query: Option<&UrlSearchParams>,
) -> Result<(), String> {
    let doc = app.borrow().document.clone();
    for name in CHOICES {
        on_id(
            app,
            &doc,
            &format!("cc-shot-{name}"),
            "click",
            move |st, _| st.start_shot(name),
        )?;
    }
    on_id(app, &doc, "cc-shot-back", "click", |st, _| st.leave_shot())?;
    for id in ["cc-shot-slow", "cc-shot-loop"] {
        on_id(app, &doc, id, "change", move |st, _| {
            if let Some(input) = get_input(&st.document, id) {
                if id == "cc-shot-loop" {
                    st.bench.repeat = input.checked();
                } else {
                    st.bench.slow = input.checked();
                }
            }
        })?;
    }
    let id = query.and_then(|q| q.get("shot"));
    if let Some(name) = CHOICES
        .into_iter()
        .find(|&name| Some(name) == id.as_deref())
    {
        app.borrow_mut().start_shot(name);
    }
    Ok(())
}

pub(super) fn select(doc: &Document, selection: Option<&str>) {
    for name in CHOICES {
        if let Some(button) = doc.get_element_by_id(&format!("cc-shot-{name}")) {
            let _ = button.set_attribute(
                "aria-pressed",
                if selection == Some(name) {
                    "true"
                } else {
                    "false"
                },
            );
        }
    }
}
