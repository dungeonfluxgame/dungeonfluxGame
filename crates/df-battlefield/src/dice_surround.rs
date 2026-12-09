//! The words and marks around the dice tray (the look is `static/battle-dice.css`): who rolls what
//! and why, the number needed and its gauge, the modifiers as chips, the number slamming in, the
//! total counting up through the chips, the stamp of the outcome, a close call's note, the
//! target's Hit Point bar, and in a compact moment a tag under each die. Text is set as text,
//! never as markup. Each frame writes only what changed.
use std::collections::BTreeMap;

use wasm_bindgen::JsCast;
use web_sys::{Document, Element, HtmlElement};

use crate::dice_moment::{DicePace, Playing};
use crate::dice_roll::{ChipTone, NaturalRoll, RollOutcome, RollView};

/// The tray's place on the page, as shares of its width and height: in the lower left corner,
/// inside the TV-safe margin with its gauge, a quarter of the page wide, so the follow's
/// two-shot stays in sight over and right of it while the die rolls.
pub const TRAY_LEFT_SHARE: f32 = 0.12;
pub const TRAY_TOP_SHARE: f32 = 0.68;
pub const TRAY_WIDTH_SHARE: f32 = 0.24;
pub const TRAY_HEIGHT_SHARE: f32 = 0.27;
/// The gauge's top number is at least this, and at least this far above the number needed.
const GAUGE_LEAST_TOP: i64 = 25;
const GAUGE_HEADROOM: i64 = 6;
/// The share of the time from the reveal to the counted total spent on the bare die alone.
const SLAM_SHARE: f32 = 0.4;

/// The moment's stage, as the stage element's class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Hidden,
    Arriving,
    Rolling,
    Breath,
    Revealed,
    Stamped,
    Leaving,
}

impl Stage {
    fn class(self) -> &'static str {
        match self {
            Self::Hidden => "dice-stage",
            Self::Arriving => "dice-stage shown arriving",
            Self::Rolling => "dice-stage shown rolling",
            Self::Breath => "dice-stage shown rolling breath",
            Self::Revealed => "dice-stage shown revealed",
            Self::Stamped => "dice-stage shown revealed stamped",
            Self::Leaving => "dice-stage shown revealed stamped leaving",
        }
    }
}

pub struct DiceSurround {
    document: Document,
    body: HtmlElement,
    stage: HtmlElement,
    headline: Element,
    detail: Element,
    need: Element,
    gauge_fill: HtmlElement,
    gauge_mark: HtmlElement,
    gauge_number: Element,
    value: Element,
    chips: Element,
    stamp: Element,
    close_call: Element,
    health_name: Element,
    health_bar: HtmlElement,
    health_numbers: Element,
    tags: Element,
    /// The roll shown (its sequence number and start), its stage, its classes and what the count
    /// shows, so a frame writes only changes.
    shown_key: Option<(u64, u64)>,
    shown_stage: Stage,
    classes: String,
    shown_number: Option<i64>,
    shown_applied: usize,
    gauge_top: i64,
    /// The health after the roll, its bar's share and its words, shown once the die lands.
    health_after_share: Option<f32>,
    health_after_words: Option<String>,
    /// Whether the count has reached the number needed.
    reached: bool,
}

fn element(document: &Document, tag: &str, class: &str, parent: &Element) -> Option<Element> {
    let created = document.create_element(tag).ok()?;
    created.set_class_name(class);
    parent.append_child(&created).ok()?;
    Some(created)
}

fn html(element: Element) -> Option<HtmlElement> {
    element.dyn_into::<HtmlElement>().ok()
}

/// Sets one style property; a refused one is set again by the next change.
fn style(element: &HtmlElement, property: &str, value: &str) {
    let _ = element.style().set_property(property, value);
}

fn percent(share: f32) -> String {
    format!("{:.2}%", share.clamp(0.0, 1.0) * 100.0)
}

/// A close call's note: reached exactly, or missed by one.
fn close_call_words(roll: &RollView) -> Option<String> {
    let need = roll.need.as_ref()?;
    match (roll.natural, roll.margin?) {
        (Some(_), _) => None,
        (None, 0) => Some(format!("By a hair: exactly the {} needed", need.number)),
        (None, -1) => Some(format!("By a hair: one short of {}", need.number)),
        _ => None,
    }
}

impl DiceSurround {
    pub fn new(document: &Document) -> Option<Self> {
        let body = document.body()?;
        let stage = html(element(document, "section", "dice-stage", &body)?)?;
        style(&stage, "left", &percent(TRAY_LEFT_SHARE));
        style(&stage, "top", &percent(TRAY_TOP_SHARE));
        style(&stage, "width", &percent(TRAY_WIDTH_SHARE));
        style(&stage, "height", &percent(TRAY_HEIGHT_SHARE));
        let heading = element(document, "header", "dice-heading", &stage)?;
        let headline = element(document, "h2", "dice-headline", &heading)?;
        let detail = element(document, "p", "dice-detail", &heading)?;
        let need = element(document, "p", "dice-need", &heading)?;
        let gauge = element(document, "div", "dice-gauge", &stage)?;
        let gauge_fill = html(element(document, "div", "dice-gauge-fill", &gauge)?)?;
        let gauge_mark = html(element(document, "div", "dice-gauge-mark", &gauge)?)?;
        let gauge_number = element(document, "span", "dice-gauge-number", &gauge_mark)?;
        let value = element(document, "div", "dice-value", &stage)?;
        let chips = element(document, "ul", "dice-chips", &stage)?;
        let stamp = element(document, "div", "dice-stamp", &stage)?;
        let close_call = element(document, "div", "dice-close", &stage)?;
        let health = element(document, "div", "dice-health", &stage)?;
        let health_name = element(document, "span", "dice-health-name", &health)?;
        let health_track = element(document, "div", "dice-health-track", &health)?;
        let health_bar = html(element(document, "div", "dice-health-bar", &health_track)?)?;
        let health_numbers = element(document, "span", "dice-health-numbers", &health)?;
        let tags = element(document, "div", "dice-tags", &body)?;
        Some(Self {
            document: document.clone(),
            body,
            stage,
            headline,
            detail,
            need,
            gauge_fill,
            gauge_mark,
            gauge_number,
            value,
            chips,
            stamp,
            close_call,
            health_name,
            health_bar,
            health_numbers,
            tags,
            shown_key: None,
            shown_stage: Stage::Hidden,
            classes: String::new(),
            shown_number: None,
            shown_applied: 0,
            gauge_top: GAUGE_LEAST_TOP,
            health_after_share: None,
            health_after_words: None,
            reached: false,
        })
    }

    /// Shows `playing` at `now_ms`, its dice at `die_points` (CSS pixels on the page, by die of
    /// the roll), naming combatants by `names`; hides the surround without one.
    pub fn update(
        &mut self,
        playing: Option<&Playing>,
        now_ms: f64,
        die_points: &[Option<[f32; 2]>],
        names: &BTreeMap<String, String>,
    ) {
        let Some(playing) = playing else {
            self.set_stage(Stage::Hidden);
            self.shown_key = None;
            return;
        };
        let roll = &playing.roll;
        let key = (roll.seq, playing.started_ms.to_bits());
        if self.shown_key != Some(key) {
            self.shown_key = Some(key);
            self.fill(roll, playing.pace, names);
            self.shown_stage = Stage::Hidden;
        }
        let elapsed_ms = playing.elapsed_ms(now_ms);
        let times = &playing.times;
        let stage = if elapsed_ms >= times.leave_ms {
            Stage::Leaving
        } else if elapsed_ms >= times.stamp_ms && roll.outcome.is_some() {
            Stage::Stamped
        } else if elapsed_ms >= times.reveal_ms {
            Stage::Revealed
        } else if times.breath_share(elapsed_ms) > 0.0 {
            Stage::Breath
        } else if elapsed_ms >= times.throw_ms {
            Stage::Rolling
        } else {
            Stage::Arriving
        };
        self.set_stage(stage);
        if elapsed_ms >= times.reveal_ms {
            let count_span = (times.counted_ms - times.reveal_ms).max(1.0);
            let progress = (elapsed_ms - times.reveal_ms) / count_span;
            self.count(roll, progress);
        }
        if playing.pace == DicePace::Compact {
            self.place_tags(die_points);
        }
    }

    /// Writes `roll`'s words, chips, gauge, stamp and bar, at their starting state.
    fn fill(&mut self, roll: &RollView, pace: DicePace, names: &BTreeMap<String, String>) {
        let named = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.to_owned());
        self.headline.set_text_content(Some(&roll.headline));
        self.detail
            .set_text_content(Some(roll.detail.as_deref().unwrap_or("")));
        let need_words = roll.need.as_ref().map_or_else(String::new, |need| {
            format!("Needs {} {} ({})", need.number, need.reaching, need.from)
        });
        self.need.set_text_content(Some(&need_words));
        self.value.set_text_content(Some(""));
        self.shown_number = None;
        self.shown_applied = 0;
        self.reached = false;
        self.chips.set_text_content(None);
        for chip in &roll.chips {
            let tone = match chip.tone {
                ChipTone::Bonus => "bonus",
                ChipTone::Penalty => "penalty",
                ChipTone::Note => "note",
            };
            if let Some(item) = element(
                &self.document,
                "li",
                &format!("dice-chip {tone}"),
                &self.chips,
            ) {
                item.set_text_content(Some(&chip.text));
            }
        }
        if let Some(need) = &roll.need {
            self.gauge_top = GAUGE_LEAST_TOP
                .max(need.number + GAUGE_HEADROOM)
                .max(roll.total + 2);
            style(
                &self.gauge_mark,
                "bottom",
                &percent(need.number as f32 / self.gauge_top as f32),
            );
            self.gauge_number
                .set_text_content(Some(&need.number.to_string()));
        }
        style(&self.gauge_fill, "height", "0%");
        self.stamp
            .set_text_content(Some(roll.outcome.map_or("", RollOutcome::words)));
        let note = match roll.natural {
            Some(NaturalRoll::Twenty) => Some("Natural 20".to_owned()),
            Some(NaturalRoll::One) => Some("Natural 1".to_owned()),
            None => close_call_words(roll),
        };
        self.close_call
            .set_text_content(Some(note.as_deref().unwrap_or("")));
        self.health_after_share = None;
        self.health_after_words = None;
        if let Some(health) = &roll.health {
            let maximum = health.maximum.max(1) as f32;
            self.health_name.set_text_content(Some(&health.name));
            // The hit points before the roll until its die lands, then the change.
            self.health_numbers
                .set_text_content(Some(&format!("{} HP", health.before)));
            self.health_after_words =
                Some(format!("{} \u{2192} {} HP", health.before, health.after));
            style(
                &self.health_bar,
                "width",
                &percent(health.before as f32 / maximum),
            );
            self.health_after_share = Some(health.after as f32 / maximum);
        }
        self.tags.set_text_content(None);
        if pace == DicePace::Compact {
            for die in &roll.dice {
                let Some(tag) = element(&self.document, "div", "dice-tag", &self.tags) else {
                    continue;
                };
                let who = die.roller.as_deref().map(named).unwrap_or_default();
                let sum = match (die.bonus, die.total) {
                    (Some(bonus), Some(total)) => format!("{} {bonus:+} = {total}", die.value),
                    _ => die.value.to_string(),
                };
                if let Some(name) = element(&self.document, "span", "dice-tag-name", &tag) {
                    name.set_text_content(Some(&who));
                }
                if let Some(total) = element(&self.document, "span", "dice-tag-total", &tag) {
                    total.set_text_content(Some(&sum));
                }
                if !die.kept {
                    tag.set_class_name("dice-tag set-aside");
                }
            }
        }
        let tone = match roll.outcome {
            Some(outcome) if outcome.favours_roller() => " good",
            Some(_) => " bad",
            None => "",
        };
        let natural = match roll.natural {
            Some(NaturalRoll::Twenty) => " natural-twenty",
            Some(NaturalRoll::One) => " natural-one",
            None => "",
        };
        let close = if close_call_words(roll).is_some() {
            " close-call"
        } else {
            ""
        };
        let pace = match pace {
            DicePace::Full => " full",
            DicePace::Quick => " quick",
            DicePace::Compact => " compact",
        };
        let need = if roll.need.is_some() { "" } else { " no-need" };
        let health = if roll.health.is_some() {
            " has-health"
        } else {
            ""
        };
        self.classes = format!(
            " kind-{}{pace}{tone}{natural}{close}{need}{health}",
            roll.kind.key()
        );
    }

    fn set_stage(&mut self, stage: Stage) {
        if stage == self.shown_stage {
            return;
        }
        self.shown_stage = stage;
        self.apply_classes();
        if matches!(stage, Stage::Revealed | Stage::Stamped | Stage::Leaving)
            && let Some(share) = self.health_after_share
        {
            style(&self.health_bar, "width", &percent(share));
            self.health_numbers
                .set_text_content(self.health_after_words.as_deref());
        }
        let in_moment = !matches!(stage, Stage::Hidden | Stage::Leaving);
        let body_classes = self.body.class_list();
        // The class only dims the name plates under the tray; a refusal leaves them lit.
        let _ = if in_moment {
            body_classes.add_1("dice-moment")
        } else {
            body_classes.remove_1("dice-moment")
        };
        let tags_shown = in_moment && self.classes.contains(" compact");
        let _ = if tags_shown {
            self.tags.class_list().add_1("shown")
        } else {
            self.tags.class_list().remove_1("shown")
        };
    }

    /// Sets the stage element's classes: its stage, the roll's, and whether the count reached
    /// the number needed.
    fn apply_classes(&self) {
        let stage = self.shown_stage;
        let mut classes = stage.class().to_owned();
        if stage != Stage::Hidden {
            classes.push_str(&self.classes);
            if self.reached {
                classes.push_str(" reached");
            }
        }
        self.stage.set_class_name(&classes);
    }

    /// The number `progress` (0 at the reveal, 1 at the counted total) into the count: the kept
    /// dice alone first, then each modifier chip lit and added in turn, then the total.
    fn count(&mut self, roll: &RollView, progress: f32) {
        let kept: i64 = roll
            .dice
            .iter()
            .filter(|die| die.kept)
            .map(|die| i64::from(die.value))
            .sum();
        let amounts: Vec<(usize, i64)> = roll
            .chips
            .iter()
            .enumerate()
            .filter_map(|(index, chip)| Some((index, chip.amount?)))
            .collect();
        let counting = ((progress - SLAM_SHARE) / (1.0 - SLAM_SHARE)).clamp(0.0, 1.0);
        let applied = if progress >= 1.0 {
            amounts.len()
        } else {
            (counting * amounts.len() as f32).floor() as usize
        };
        let number = if progress >= 1.0 {
            roll.total
        } else {
            kept + amounts[..applied]
                .iter()
                .map(|(_, amount)| amount)
                .sum::<i64>()
        };
        if self.shown_number != Some(number) {
            self.shown_number = Some(number);
            self.value.set_text_content(Some(&number.to_string()));
            style(
                &self.gauge_fill,
                "height",
                &percent(number as f32 / self.gauge_top as f32),
            );
            let reached = roll.need.as_ref().is_some_and(|need| number >= need.number);
            if reached != self.reached {
                self.reached = reached;
                self.apply_classes();
            }
        }
        if applied != self.shown_applied {
            let children = self.chips.children();
            for (index, _) in &amounts[..applied] {
                if let Some(chip) = children.item(*index as u32) {
                    let _ = chip.class_list().add_1("applied");
                }
            }
            self.shown_applied = applied;
        }
    }

    /// Puts each die's tag under its die.
    fn place_tags(&self, die_points: &[Option<[f32; 2]>]) {
        let tags = self.tags.children();
        for (index, point) in die_points.iter().enumerate() {
            let (Some(tag), Some([x, y])) = (tags.item(index as u32), point) else {
                continue;
            };
            if let Ok(tag) = tag.dyn_into::<HtmlElement>() {
                style(&tag, "transform", &format!("translate({x:.0}px, {y:.0}px)"));
            }
        }
    }
}
