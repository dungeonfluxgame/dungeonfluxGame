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

/// The creator preview tray's place on the page, as shares of its width and height: in the
/// lower left corner,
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
    choice: Element,
    need: Element,
    gauge_fill: HtmlElement,
    gauge_mark: HtmlElement,
    gauge_number: Element,
    value: Element,
    chips: HtmlElement,
    stamp: Element,
    close_call: Element,
    health_name: Element,
    health_bar: HtmlElement,
    health_numbers: Element,
    tags: Element,
    /// The roll shown (its sequence number and start), its stage, its classes and what the count
    /// shows, so a frame writes only changes.
    /// The die can settle while its projectile is still airborne.
    contacts: BTreeMap<u64, f64>,
    close_attacks: std::collections::BTreeSet<u64>,
    attack_number: BTreeMap<u64, usize>,
    damage_feature: BTreeMap<u64, &'static str>,
    shown_key: Option<(u64, u64)>,
    shown_stage: Stage,
    classes: String,
    shown_number: Option<i64>,
    shown_applied: usize,
    gauge_top: i64,
    /// The health after the roll, its bar's share and its words, shown once the die lands.
    health_after_share: Option<(f64, &'static str)>,
    health_after_words: Option<String>,
    /// Whether the count has reached the number needed.
    reached: bool,
    /// Whose turn it is now (`set_turn`), and whose it was when the shown roll began: once its
    /// number shows, a roll from a turn that has passed goes at once.
    turn: Option<String>,
    shown_turn: Option<String>,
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
        let heading = element(document, "header", "dice-heading", &stage)?;
        let headline = element(document, "h2", "dice-headline", &heading)?;
        let detail = element(document, "p", "dice-detail", &heading)?;
        let choice = element(document, "p", "dice-choice", &heading)?;
        let need = element(document, "p", "dice-need", &heading)?;
        let gauge = element(document, "div", "dice-gauge", &stage)?;
        let gauge_fill = html(element(document, "div", "dice-gauge-fill", &gauge)?)?;
        let gauge_mark = html(element(document, "div", "dice-gauge-mark", &gauge)?)?;
        let gauge_number = element(document, "span", "dice-gauge-number", &gauge_mark)?;
        let value = element(document, "div", "dice-value", &stage)?;
        let chips = html(element(document, "ul", "dice-chips", &stage)?)?;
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
            choice,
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
            contacts: BTreeMap::new(),
            close_attacks: Default::default(),
            attack_number: BTreeMap::new(),
            damage_feature: BTreeMap::new(),
            shown_key: None,
            shown_stage: Stage::Hidden,
            classes: String::new(),
            shown_number: None,
            shown_applied: 0,
            gauge_top: GAUGE_LEAST_TOP,
            health_after_share: None,
            health_after_words: None,
            reached: false,
            turn: None,
            shown_turn: None,
        })
    }

    pub fn track_melee(&mut self, battle: &crate::wire::BattleView) {
        use crate::animator::{ATTACK_EVENT, TURN_EVENT};
        self.attack_number.clear();
        self.damage_feature.clear();
        let lines: Vec<_> = battle.feed.iter().collect();
        for (index, line) in lines.iter().enumerate() {
            // Match the effect's real delivery event. Never guess a
            // feature from the class, die shape or previous attacker.
            let feature = match line.cue.as_ref().and_then(|c| c.feature.as_deref()) {
                Some("frenzy") => "Frenzy",
                Some("sneak_attack") => "Sneak Attack",
                Some("divine_smite") => "Divine Smite",
                _ => continue,
            };
            if let Some(i) = crate::dice_moment::delivering_attack(&lines, index) {
                self.damage_feature.insert(lines[i].seq, feature);
            }
        }
        let mut counts = BTreeMap::new();
        for line in &battle.feed {
            if line.kind == TURN_EVENT {
                counts.clear();
            } else if line.kind == ATTACK_EVENT
                && let Some(id) = line.actor.as_deref()
            {
                let count = counts.entry(id).or_insert(0);
                *count += 1;
                self.attack_number.insert(line.seq, *count);
            }
        }
        self.close_attacks = battle
            .feed
            .iter()
            .filter(|line| {
                line.cue
                    .as_ref()
                    .is_some_and(|c| c.kind == crate::wire::CueKind::Melee)
            })
            .map(|line| line.seq)
            .collect();
    }

    pub fn record_contacts(&mut self, strikes: &[crate::vfx_play::Landing], now_ms: f64) {
        self.contacts.retain(|_, at| *at > now_ms);
        for strike in strikes {
            if strike.kind == crate::vfx_play::LandingKind::Strike {
                self.contacts
                    .entry(strike.seq)
                    .and_modify(|t| *t = t.min(strike.at_ms))
                    .or_insert(strike.at_ms);
            }
        }
    }

    pub fn reset_contacts(&mut self) {
        self.contacts.clear();
    }

    /// Learns whose turn it is (`None` between turns).
    pub fn set_turn(&mut self, active: Option<&str>) {
        if self.turn.as_deref() != active {
            self.turn = active.map(str::to_owned);
        }
    }

    /// Shows `playing` at `now_ms`, its dice at `die_points` (CSS pixels on the page, by die of
    /// the roll), naming combatants by `names`; hides the surround without one, and a roll whose
    /// number has shown once the turn it began in has passed (`set_turn`), so a new turn never
    /// shows the last one's caption.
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
            self.shown_turn = self.turn.clone();
            self.fill(roll, playing.pace, names);
            self.shown_stage = Stage::Hidden;
        }
        let elapsed_ms = playing.elapsed_ms(now_ms);
        let times = &playing.times;
        if self.turn != self.shown_turn && elapsed_ms >= times.leave_ms {
            self.set_stage(Stage::Hidden);
            return;
        }
        let stage = if elapsed_ms >= times.leave_ms {
            Stage::Leaving
        } else if elapsed_ms >= times.reveal_ms
            && roll.outcome.is_some()
            && self.contacts.get(&roll.seq).is_none_or(|&at| now_ms >= at)
        {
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
            // Show the physical roll in its chip, and its final sum in the badge
            // together. Even a miss on the last beat of a turn gets its verdict.
            if roll.area_cast.is_some() {
                style(&self.chips, "visibility", "visible");
            } else {
                self.count(roll, 1.0, die_points);
            }
        }
        if playing.pace == DicePace::Compact || matches!(stage, Stage::Revealed | Stage::Stamped) {
            if die_points.is_empty()
                || (elapsed_ms >= times.reveal_ms + 550.
                    && roll.health.as_ref().is_some_and(|bar| bar.after == 0))
            {
                let _ = self.tags.class_list().remove_1("shown");
            } else {
                self.place_tags(die_points);
            }
        }
    }

    /// Writes `roll`'s words, chips, gauge, stamp and bar, at their starting state.
    fn fill(&mut self, roll: &RollView, pace: DicePace, names: &BTreeMap<String, String>) {
        let named = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.to_owned());
        if let DicePace::DamageAfterHit { seq, outcome, .. } = pace {
            let target = roll.target.as_deref().map(named).unwrap_or_default();
            let mut headline = if outcome == RollOutcome::Miss {
                format!("Glancing damage to {target}")
            } else {
                format!("{} · Damage to {target}", outcome.words())
            };
            if let Some(name) = self.damage_feature.get(&seq) {
                headline.push_str(" · ");
                headline.push_str(name);
            }
            self.headline.set_text_content(Some(&headline));
        } else {
            self.headline.set_text_content(Some(&roll.headline));
        }
        let detail = roll.detail.as_deref().unwrap_or("");
        let number = self
            .attack_number
            .get(&roll.seq)
            .map_or_else(String::new, |n| format!("Attack {n} · "));
        if let DicePace::DamageAfterHit {
            total,
            outcome,
            kept_d20,
            other_d20,
            ..
        } = pace
        {
            let label = if matches!(
                outcome,
                crate::dice_roll::RollOutcome::Saved | crate::dice_roll::RollOutcome::Failed
            ) {
                "Save"
            } else {
                "Attack"
            };
            let mut line = match (kept_d20, other_d20) {
                (Some(face), Some(other)) => {
                    format!("Kept {face} · Dropped {other} · {label} {total}")
                }
                (Some(face), None) => format!("Kept {face} · {label} {total}"),
                (None, _) => format!("{label} total {total}"),
            };
            if !detail.is_empty() {
                line.push_str(" · ");
                line.push_str(detail);
            }
            self.detail.set_text_content(Some(&line));
        } else if self.attack_number.contains_key(&roll.seq)
            && let Some(item) = detail.strip_prefix("with ")
        {
            let mode = if self.close_attacks.contains(&roll.seq) {
                "Melee"
            } else {
                "Ranged"
            };
            self.detail
                .set_text_content(Some(&format!("{number}{mode} · {}", item.to_lowercase())));
        } else {
            self.detail.set_text_content(Some(detail));
        }
        let need_words = roll.need.as_ref().map_or_else(String::new, |need| {
            let cover = roll.chips.iter().find_map(|c| {
                let (_, tail) = c.text.split_once(" cover: +")?;
                tail.split_once(" AC ")?.0.parse::<i64>().ok()
            });
            if let Some(bonus) = cover {
                let degree = match bonus {
                    2 => "half cover",
                    5 => "three-quarters cover",
                    _ => "cover",
                };
                format!(
                    "Needs {} {} (AC {} + {} {degree})",
                    need.number,
                    need.reaching,
                    need.number - bonus,
                    bonus
                )
            } else {
                format!("Needs {} {} ({})", need.number, need.reaching, need.from)
            }
        });
        self.choice.set_text_content(roll.choice(false).as_deref());
        let _ = self.choice.toggle_attribute_with_force(
            "data-low",
            roll.mode == crate::dice_roll::RollMode::Disadvantage,
        );
        self.need.set_text_content(Some(&need_words));
        self.value.set_text_content(Some(""));
        self.shown_number = None;
        self.shown_applied = 0;
        self.reached = false;
        self.chips.set_text_content(None);
        style(
            &self.chips,
            "visibility",
            if roll.area_cast.is_some() {
                "hidden"
            } else {
                "visible"
            },
        );
        let _ = self.chips.remove_attribute("data-roll");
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
                let mut text = chip.text.clone();
                if roll.mode != crate::dice_roll::RollMode::Normal
                    && let Some(reason) = text
                        .strip_prefix("Advantage: ")
                        .or_else(|| text.strip_prefix("Disadvantage: "))
                {
                    text = reason.to_owned();
                }
                if let Some(gear) = detail.strip_prefix("with ")
                    && let Some((bonus, name)) = text.split_once(' ')
                    && name.eq_ignore_ascii_case(gear)
                {
                    text = format!("{bonus} {}", gear.to_lowercase());
                }
                item.set_text_content(Some(&text));
                if chip.amount.is_none()
                    && chip.text.contains(" cover: +")
                    && need_words.contains(" cover)")
                {
                    let _ = item.set_attribute("hidden", "");
                }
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
            let (share, tone) = crate::hud::health_of(health.before, health.maximum);
            self.health_name.set_text_content(Some(&health.name));
            // The hit points before the roll until its die lands, then the change.
            self.health_numbers
                .set_text_content(Some(&format!("{} / {} HP", health.before, health.maximum)));
            let mut result = format!(
                "{} → {} / {} HP",
                health.before, health.after, health.maximum
            );
            if roll.kind == crate::dice_roll::RollKind::Damage
                && health.after == 0
                && roll.total > health.before
            {
                result.push_str(&format!(" · {} overkill", roll.total - health.before));
            }
            self.health_after_words = Some(result);
            style(&self.health_bar, "width", &percent(share as f32));
            let _ = self.health_bar.set_attribute("data-health", tone);
            self.health_after_share = Some(crate::hud::health_of(health.after, health.maximum));
        }
        self.tags.set_text_content(None);
        let faces = pace != DicePace::Compact
            && (1..=4).contains(&roll.dice.len())
            && roll.dice.iter().all(|d| d.tracks.len() == 1);
        let _ = self.tags.toggle_attribute_with_force("data-face", faces);
        if faces {
            // Repeat the rolled face below the corresponding physical die.
            for die in &roll.dice {
                if let Some(tag) = element(&self.document, "div", "dice-tag face", &self.tags) {
                    tag.set_text_content(Some(&die.value.to_string()));
                    if !die.kept {
                        tag.set_class_name("dice-tag face set-aside");
                    }
                }
            }
        } else if pace == DicePace::Compact {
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
        let group = if pace == DicePace::AreaDamage {
            " area-damage"
        } else {
            ""
        };
        let pace = match pace {
            DicePace::Full | DicePace::Hit => " full",
            DicePace::Quick
            | DicePace::DamageAfterHit { .. }
            | DicePace::AreaDamage
            | DicePace::Volley { .. } => " quick",
            DicePace::Compact => " compact",
        };
        let need = if roll.need.is_some() { "" } else { " no-need" };
        let health = if roll.health.is_some() {
            " has-health"
        } else {
            ""
        };
        self.classes = format!(
            " kind-{}{pace}{tone}{natural}{close}{need}{health}{group}",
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
            && let Some((share, tone)) = self.health_after_share
        {
            style(&self.health_bar, "width", &percent(share as f32));
            let _ = self.health_bar.set_attribute("data-health", tone);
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
        let tags_shown = in_moment
            && (self.classes.contains(" compact")
                || (self.tags.has_attribute("data-face")
                    && matches!(stage, Stage::Revealed | Stage::Stamped)));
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
    fn count(&mut self, roll: &RollView, progress: f32, die_points: &[Option<[f32; 2]>]) {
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
            if self.shown_number.is_none() {
                self.choice.set_text_content(roll.choice(true).as_deref());
            }
            if self.shown_number.is_none() && !amounts.is_empty() {
                let label = if roll.kind == crate::dice_roll::RollKind::Damage {
                    "Damage dice"
                } else {
                    "Roll"
                };
                let values = if roll.kind == crate::dice_roll::RollKind::Damage
                    && (2..=4).contains(&roll.dice.len())
                {
                    crate::dice_floor::damage_caption(&roll.dice, die_points)
                } else {
                    kept.to_string()
                };
                let _ = self
                    .chips
                    .set_attribute("data-roll", &format!("{label} {values}"));
            }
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

    /// Keep the value attached to the die, clear of the result and matte.
    fn place_tags(&self, die_points: &[Option<[f32; 2]>]) {
        use crate::dice_floor::{Edge, FaceRoom};
        let tags = self.tags.children();
        let damage = self.stage.class_list().contains("kind-damage");
        let mut room = self
            .tags
            .has_attribute("data-face")
            .then(|| {
                let root = self.document.document_element()?;
                let size = [root.client_width() as f32, root.client_height() as f32];
                let [w, h] = size;
                let tv = w > 820.
                    && h > 500.
                    && w >= h * 4. / 3.
                    && self
                        .document
                        .body()
                        .is_some_and(|body| !body.class_list().contains("dev-panels"));
                // Keep the margin through the transition out. A roll can outlast
                // the combat beat, and must not jump sides during the fade.
                let matte = if tv {
                    (0.5 * h - 0.23 * w).clamp(0., 0.085 * h)
                } else {
                    0.
                };
                let rect = |b: web_sys::DomRect| {
                    [
                        b.left() as f32,
                        b.top() as f32,
                        b.right() as f32,
                        b.bottom() as f32,
                    ]
                };
                let mut obstacles = vec![rect(self.stage.get_bounding_client_rect())];
                // The TV matte fades the HUD with opacity, which leaves
                // its layout boxes in place over the rightmost dice.
                let impact = tv && self.body.class_list().contains("hero-impact");
                let panels: &[&str] = if impact {
                    &[".banner.over"]
                } else {
                    &[".ladder:not([data-off]):not(.hidden)", ".banner"]
                };
                for &selector in panels {
                    if let Some(element) = self.document.query_selector(selector).ok().flatten() {
                        obstacles.push(rect(element.get_bounding_client_rect()));
                    }
                }
                Some(FaceRoom {
                    size,
                    obstacles,
                    matte,
                })
            })
            .flatten();
        for (index, point) in die_points.iter().enumerate() {
            let Some(tag) = tags
                .item(index as u32)
                .and_then(|t| t.dyn_into::<HtmlElement>().ok())
            else {
                continue;
            };
            let position = point.and_then(|p| {
                if let Some(room) = room.as_mut() {
                    // The DOM nodes are fresh for each roll. Their side
                    // stays with that roll through the entire camera move.
                    let attached = match tag.get_attribute("data-edge").as_deref() {
                        Some("above") => Some(Edge::Above),
                        Some("below") => Some(Edge::Below),
                        Some("left") => Some(Edge::Left),
                        Some("right") => Some(Edge::Right),
                        _ => None,
                    };
                    let (at, edge) = room.tag(p, die_points, damage, attached)?;
                    let edge = match edge {
                        Edge::Above => "above",
                        Edge::Below => "below",
                        Edge::Left => "left",
                        Edge::Right => "right",
                    };
                    let _ = tag.set_attribute("data-edge", edge);
                    Some(at)
                } else {
                    Some(p)
                }
            });
            if let Some([x, y]) = position {
                style(&tag, "visibility", "visible");
                style(&tag, "transform", &format!("translate({x:.0}px, {y:.0}px)"));
            } else {
                style(&tag, "visibility", "hidden");
            }
        }
    }
}
