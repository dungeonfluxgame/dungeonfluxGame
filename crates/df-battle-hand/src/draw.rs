//! The hand's elements, built from a [`HandView`]. Words come from the host; the page adds only
//! its own labels. Player and hero text is set as text, never as markup. A tappable element
//! carries `data-do` (what a tap does) and, for an option, `data-option` (the id it sends).
use std::borrow::Cow;

use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Element, Node};

use crate::wire::{
    Economy, HandOption, HandPhase, HandSide, HandView, HeroEntry, HeroSheet, MapFigure, MapStep,
    MoveMap, Offer, OfferKind, OptionGroup, OptionGroupKind, OptionId, RollAsk, RollResult,
};

/// A tap's meaning, in `data-do`.
pub const DO_ACT: &str = "act";
pub const DO_CLAIM: &str = "claim";
pub const DO_RELEASE: &str = "release";
pub const DO_HERO: &str = "hero";
pub const DO_HEROES: &str = "heroes";
pub const DO_SQUARE: &str = "square";
/// Rolls the dice asked for; `data-stamp` is the ask's stamp.
pub const DO_ROLL: &str = "roll";
/// Advances an active gauntlet to its next wave after a hero victory.
pub const DO_NEXT_WAVE: &str = "next-wave";

/// How many feed lines show while another creature acts.
const FEED_SHOWN: usize = 6;
/// How many feed lines show on the hero's own move: what its last choice did.
const FEED_SHOWN_ON_TURN: usize = 2;
/// The widest a map square is drawn, in CSS pixels; a map wider than the phone shrinks them.
const MAXIMUM_SQUARE_PX: u16 = 44;

/// Puts `child` last in `parent`.
pub fn add(parent: &Element, child: &Element) -> Result<(), JsValue> {
    parent.append_child(child).map(|_| ())
}

/// Makes `slot`'s children match `fresh`, keeping every node that did not change, so a control
/// under a finger survives a redraw and an entrance animation plays once.
pub fn patch(slot: &Node, fresh: &[Node]) -> Result<(), JsValue> {
    let existing = slot.child_nodes();
    let kept = fresh.len();
    for (index, next) in fresh.iter().enumerate() {
        match existing.item(index as u32) {
            Some(current) => patch_node(slot, &current, next)?,
            None => {
                slot.append_child(next)?;
            }
        }
    }
    while let Some(extra) = existing.item(kept as u32) {
        slot.remove_child(&extra)?;
    }
    Ok(())
}

fn patch_node(parent: &Node, current: &Node, next: &Node) -> Result<(), JsValue> {
    if current.is_equal_node(Some(next)) {
        return Ok(());
    }
    if let (Some(old), Some(new)) = (current.dyn_ref::<Element>(), next.dyn_ref::<Element>()) {
        let old_tag = old.tag_name();
        if old_tag == new.tag_name() {
            let is_details = old_tag.eq_ignore_ascii_case("details");
            for name in old.get_attribute_names().iter() {
                let Some(name) = name.as_string() else {
                    continue;
                };
                if is_details && name == "open" {
                    continue;
                }
                if !new.has_attribute(&name) {
                    old.remove_attribute(&name)?;
                }
            }
            for name in new.get_attribute_names().iter() {
                let Some(name) = name.as_string() else {
                    continue;
                };
                let value = new.get_attribute(&name).unwrap_or_default();
                if old.get_attribute(&name).as_deref() != Some(value.as_str()) {
                    old.set_attribute(&name, &value)?;
                }
            }
            let children = next.child_nodes();
            let count = children.length();
            if count == 0 {
                return patch(current, &[]);
            }
            if count == 1 {
                return match children.item(0) {
                    Some(only) => patch(current, &[only]),
                    None => patch(current, &[]),
                };
            }
            let mut fresh = Vec::with_capacity(count as usize);
            for index in 0..count {
                if let Some(child) = children.item(index) {
                    fresh.push(child);
                }
            }
            return patch(current, &fresh);
        }
    }
    if current.node_type() == Node::TEXT_NODE && next.node_type() == Node::TEXT_NODE {
        current.set_node_value(next.node_value().as_deref());
        return Ok(());
    }
    parent.replace_child(next, current).map(|_| ())
}

pub fn element(document: &Document, tag: &str, class: &str) -> Result<Element, JsValue> {
    let element = document.create_element(tag)?;
    element.set_class_name(class);
    Ok(element)
}

pub fn text(document: &Document, tag: &str, class: &str, words: &str) -> Result<Element, JsValue> {
    let element = element(document, tag, class)?;
    element.set_text_content(Some(words));
    Ok(element)
}

fn button(document: &Document, class: &str, action: &str) -> Result<Element, JsValue> {
    let button = element(document, "button", class)?;
    button.set_attribute("type", "button")?;
    button.set_attribute("data-do", action)?;
    Ok(button)
}

fn side_key(side: HandSide) -> &'static str {
    match side {
        HandSide::Heroes => "heroes",
        HandSide::Enemies => "enemies",
    }
}

/// The first letter of `name`, for a medallion or a map figure.
fn initial(name: &str) -> &str {
    name.chars().next().map_or("", |ch| &name[..ch.len_utf8()])
}

/// The health colour: green, amber at half, red at a quarter.
fn health_tier(hit_points: i64, maximum: i64) -> &'static str {
    match hit_points.max(0) * 4 {
        quarters if quarters <= maximum => "red",
        quarters if quarters <= maximum * 2 => "amber",
        _ => "green",
    }
}

/// The health bar, coloured by [`health_tier`]; temporary hit points after it.
fn health(
    document: &Document,
    hit_points: i64,
    maximum: i64,
    temporary: i64,
) -> Result<Element, JsValue> {
    let bar = element(document, "div", "bh-hp")?;
    let share = |value: i64| (value.max(0) as f64 * 100.0 / maximum.max(1) as f64).min(100.0);
    bar.set_attribute("data-tier", health_tier(hit_points, maximum))?;
    let track = element(document, "div", "bh-hp-track")?;
    let fill = element(document, "div", "bh-hp-fill")?;
    fill.set_attribute("style", &format!("width:{:.1}%", share(hit_points)))?;
    add(&track, &fill)?;
    if temporary > 0 {
        let extra = element(document, "div", "bh-hp-temp")?;
        extra.set_attribute(
            "style",
            &format!(
                "left:{:.1}%;width:{:.1}%",
                share(hit_points),
                share(temporary)
            ),
        )?;
        add(&track, &extra)?;
    }
    add(&bar, &track)?;
    let words = match temporary {
        0 => format!("{hit_points} / {maximum} HP"),
        extra => format!("{hit_points} / {maximum} HP +{extra}"),
    };
    add(&bar, &text(document, "span", "bh-hp-text", &words)?)?;
    Ok(bar)
}

/// The header: who the phone plays and what it has left.
pub fn header(document: &Document, sheet: &HeroSheet) -> Result<Element, JsValue> {
    let head = element(document, "header", "bh-head")?;
    let top = element(document, "div", "bh-head-top")?;
    let medallion = text(document, "div", "bh-medallion", initial(&sheet.name))?;
    medallion.set_attribute("aria-hidden", "true")?;
    add(&top, &medallion)?;
    let who = element(document, "div", "bh-who")?;
    add(&who, &text(document, "h1", "bh-name", &sheet.name)?)?;
    add(&who, &text(document, "p", "bh-summary", &sheet.summary)?)?;
    add(&top, &who)?;
    let shields = element(document, "div", "bh-shields")?;
    if let Some(armor_class) = sheet.armor_class {
        add(&shields, &stat(document, "AC", &armor_class.to_string())?)?;
    }
    if let Some(speed_ft) = sheet.speed_ft {
        add(&shields, &stat(document, "Speed", &speed_ft.to_string())?)?;
    }
    add(&top, &shields)?;
    add(&head, &top)?;
    add(
        &head,
        &health(document, sheet.hit_points, sheet.maximum, sheet.temporary)?,
    )?;
    if sheet.controlled {
        add(&head, &economy(document, &sheet.economy)?)?;
    }
    let marks = element(document, "div", "bh-marks")?;
    for condition in &sheet.conditions {
        add(
            &marks,
            &text(document, "span", "bh-mark bh-mark-condition", condition)?,
        )?;
    }
    if let Some(spell) = &sheet.concentration {
        add(
            &marks,
            &text(
                document,
                "span",
                "bh-mark bh-mark-focus",
                &format!("Concentrating: {spell}"),
            )?,
        )?;
    }
    if let Some(saves) = sheet.death_saves {
        add(
            &marks,
            &text(
                document,
                "span",
                "bh-mark bh-mark-dying",
                &format!(
                    "Dying: {} saved, {} failed",
                    saves.successes, saves.failures
                ),
            )?,
        )?;
    }
    if marks.child_element_count() > 0 {
        add(&head, &marks)?;
    }
    if !sheet.slots.is_empty() || !sheet.uses.is_empty() {
        add(&head, &reserves(document, sheet)?)?;
    }
    Ok(head)
}

fn stat(document: &Document, name: &str, value: &str) -> Result<Element, JsValue> {
    let stat = element(document, "div", "bh-stat")?;
    add(&stat, &text(document, "span", "bh-stat-value", value)?)?;
    add(&stat, &text(document, "span", "bh-stat-name", name)?)?;
    Ok(stat)
}

/// The turn's coins: Action, Bonus Action and Reaction lit while unspent, and the feet left.
fn economy(document: &Document, economy: &Economy) -> Result<Element, JsValue> {
    let row = element(document, "div", "bh-economy")?;
    row.set_attribute("aria-label", "What is left this turn")?;
    for (name, left) in [
        ("Action", economy.action),
        ("Bonus", economy.bonus_action),
        ("Reaction", economy.reaction),
    ] {
        let coin = element(document, "div", "bh-coin")?;
        coin.set_attribute("data-spent", if left == 0 { "true" } else { "false" })?;
        let face = text(document, "span", "bh-coin-face", &left.to_string())?;
        add(&coin, &face)?;
        add(&coin, &text(document, "span", "bh-coin-name", name)?)?;
        add(&row, &coin)?;
    }
    let feet = element(document, "div", "bh-coin bh-coin-move")?;
    feet.set_attribute(
        "data-spent",
        if economy.movement_ft <= 0 {
            "true"
        } else {
            "false"
        },
    )?;
    add(
        &feet,
        &text(
            document,
            "span",
            "bh-coin-face",
            &economy.movement_ft.max(0).to_string(),
        )?,
    )?;
    add(&feet, &text(document, "span", "bh-coin-name", "Feet")?)?;
    add(&row, &feet)?;
    Ok(row)
}

/// Spell slots as pips per level, and limited feature uses. Full casters (5+ slot levels) fold
/// their slots into a 1-line summary drawer so the sticky header stays compact.
fn reserves(document: &Document, sheet: &HeroSheet) -> Result<Element, JsValue> {
    let list = element(document, "div", "bh-reserves")?;
    if sheet.slots.len() > 4 {
        let drawer = element(document, "details", "bh-slots-drawer")?;
        let summary = element(document, "summary", "bh-slots-summary")?;
        add(
            &summary,
            &text(document, "span", "bh-slots-label", "Slots")?,
        )?;
        let chips = element(document, "span", "bh-slots-chips")?;
        for slot in &sheet.slots {
            let chip = text(
                document,
                "span",
                "bh-slot-chip",
                &format!("L{}:{}", slot.level, slot.left),
            )?;
            if slot.left == 0 {
                chip.set_attribute("data-empty", "true")?;
            }
            add(&chips, &chip)?;
        }
        add(&summary, &chips)?;
        add(&drawer, &summary)?;
        let expanded = element(document, "div", "bh-slots-expanded")?;
        for slot in &sheet.slots {
            let entry = element(document, "div", "bh-reserve")?;
            add(
                &entry,
                &text(
                    document,
                    "span",
                    "bh-reserve-name",
                    &format!("Level {} slots", slot.level),
                )?,
            )?;
            add(&entry, &pips(document, slot.left, slot.maximum)?)?;
            add(&expanded, &entry)?;
        }
        add(&drawer, &expanded)?;
        add(&list, &drawer)?;
    } else {
        for slot in &sheet.slots {
            let entry = element(document, "div", "bh-reserve")?;
            add(
                &entry,
                &text(
                    document,
                    "span",
                    "bh-reserve-name",
                    &format!("Level {} slots", slot.level),
                )?,
            )?;
            add(&entry, &pips(document, slot.left, slot.maximum)?)?;
            add(&list, &entry)?;
        }
    }
    for feature in &sheet.uses {
        let entry = element(document, "div", "bh-reserve")?;
        add(
            &entry,
            &text(document, "span", "bh-reserve-name", &feature.name)?,
        )?;
        add(&entry, &pips(document, feature.left, feature.maximum)?)?;
        add(&list, &entry)?;
    }
    Ok(list)
}

/// `left` lit pips of `maximum`; a pool too large for pips is written as a number.
fn pips(document: &Document, left: u32, maximum: u32) -> Result<Element, JsValue> {
    const MAXIMUM_PIPS: u32 = 6;
    let pips = element(document, "span", "bh-pips")?;
    pips.set_attribute("aria-label", &format!("{left} of {maximum} left"))?;
    if maximum > MAXIMUM_PIPS {
        pips.set_text_content(Some(&format!("{left} / {maximum}")));
        return Ok(pips);
    }
    for index in 0..maximum {
        let pip = element(document, "i", "bh-pip")?;
        pip.set_attribute("data-lit", if index < left { "true" } else { "false" })?;
        add(&pips, &pip)?;
    }
    Ok(pips)
}

/// The list of heroes to take.
pub fn hero_list(document: &Document, heroes: &[HeroEntry]) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-pick")?;
    add(
        &section,
        &text(document, "h1", "bh-pick-title", "Choose your hero")?,
    )?;
    add(
        &section,
        &text(
            document,
            "p",
            "bh-quiet",
            "Your phone plays their turns. The rest of the table plays on.",
        )?,
    )?;
    if heroes.is_empty() {
        add(
            &section,
            &text(document, "p", "bh-quiet", "This battle has no heroes yet.")?,
        )?;
    }
    for hero in heroes {
        let card = button(document, "bh-hero-card", DO_HERO)?;
        card.set_attribute("data-hero", &hero.id)?;
        add(
            &card,
            &text(document, "span", "bh-medallion", initial(&hero.name))?,
        )?;
        let words = element(document, "span", "bh-hero-words")?;
        add(&words, &text(document, "span", "bh-hero-name", &hero.name)?)?;
        let note = if hero.controlled {
            Cow::Owned(format!("{} - played by a phone", hero.summary))
        } else {
            Cow::Borrowed(hero.summary.as_str())
        };
        add(&words, &text(document, "span", "bh-hero-note", &note)?)?;
        add(&card, &words)?;
        let health = text(
            document,
            "span",
            "bh-hero-hp",
            &format!("{} / {}", hero.hit_points, hero.maximum),
        )?;
        health.set_attribute("data-tier", health_tier(hero.hit_points, hero.maximum))?;
        add(&card, &health)?;
        add(&section, &card)?;
    }
    Ok(section)
}

/// What the hero's player sees under the header. `selected` is the map square chosen to move to;
/// `roll_shown` is false while the table still throws the hero's newest roll.
pub fn body(
    document: &Document,
    view: &HandView,
    sheet: &HeroSheet,
    selected: Option<[u16; 2]>,
    busy: bool,
    roll_shown: bool,
) -> Result<Element, JsValue> {
    // While the table still throws the newest roll, its lines wait too.
    let feed_before = match (&sheet.last_roll, roll_shown) {
        (Some(result), false) => Some(result.seq),
        _ => None,
    };
    let body = element(document, "main", "bh-body")?;
    if busy {
        body.set_attribute("data-busy", "true")?;
    }
    if view.phase == HandPhase::Ended {
        let words = match view.winner.as_deref() {
            Some("heroes") => "The heroes win.",
            Some("enemies") => "The heroes fall.",
            _ => "The battle is over.",
        };
        add(&body, &banner(document, words, "bh-banner bh-banner-end")?)?;
        if let Some(next) = &view.next_wave {
            let advance = button(
                document,
                "bh-btn bh-btn-primary bh-btn-big bh-btn-next-wave",
                DO_NEXT_WAVE,
            )?;
            add(
                &advance,
                &text(
                    document,
                    "span",
                    "bh-next-wave-title",
                    &format!("Continue to {}", next.wave_title),
                )?,
            )?;
            add(
                &advance,
                &text(
                    document,
                    "span",
                    "bh-next-wave-sub",
                    &format!(
                        "Wave {} of {} · Boss: {}",
                        next.wave_number, next.total_waves, next.boss_name
                    ),
                )?,
            )?;
            add(&body, &advance)?;
        }
        if !sheet.controlled {
            // A claim made now holds for the next battle (a restart keeps claims).
            let claim = button(document, "bh-btn bh-btn-primary bh-btn-big", DO_CLAIM)?;
            claim.set_text_content(Some(&format!("Play {} next battle", sheet.name)));
            add(&body, &claim)?;
        }
        add(&body, &feed(document, view, FEED_SHOWN, feed_before)?)?;
    } else if view.opening {
        add(&body, &opening(document, view)?)?;
    } else if !sheet.controlled {
        add(&body, &take_control(document, view, sheet, feed_before)?)?;
    } else if view.reviewing {
        add(
            &body,
            &notice(
                document,
                "bh-notice",
                "The table is reviewing the replay. Your choices return when it plays live.",
            )?,
        )?;
        add(&body, &feed(document, view, FEED_SHOWN, feed_before)?)?;
    } else if let Some(roll) = &sheet.roll {
        add(&body, &roll_section(document, roll)?)?;
    } else {
        if let Some(result) = &sheet.last_roll {
            add(&body, &roll_result(document, result, roll_shown)?)?;
        }
        match &sheet.offer {
            Some(offer) => {
                add(
                    &body,
                    &offer_section(document, view, offer, selected, feed_before)?,
                )?;
            }
            None => add(&body, &elsewhere(document, view, feed_before)?)?,
        }
    }
    add(&body, &footer(document, sheet)?)?;
    Ok(body)
}

/// The dice the hero is asked to roll: what for, which dice, and the Roll button.
fn roll_section(document: &Document, roll: &RollAsk) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-roll")?;
    let heading = banner(document, "Your roll", "bh-banner bh-banner-lit")?;
    add(
        &heading,
        &text(
            document,
            "p",
            "bh-banner-note",
            &format!("{}: {}", roll.label, roll.dice),
        )?,
    )?;
    add(&section, &heading)?;
    let throw = button(
        document,
        "bh-btn bh-btn-primary bh-btn-big bh-btn-roll",
        DO_ROLL,
    )?;
    throw.set_attribute("data-stamp", &roll.stamp.to_string())?;
    throw.set_text_content(Some(&format!("Roll {}", roll.dice)));
    add(&section, &throw)?;
    add(
        &section,
        &text(document, "p", "bh-quiet", "Your dice land on the table.")?,
    )?;
    Ok(section)
}

/// The hero's newest roll explained, as the table explains it; while the table still throws it,
/// only a line to watch the table, so the phone does not tell the ending first.
fn roll_result(document: &Document, result: &RollResult, shown: bool) -> Result<Element, JsValue> {
    let card = element(document, "section", "bh-roll-result")?;
    card.set_attribute("aria-live", "polite")?;
    if !shown {
        card.set_attribute("data-rolling", "true")?;
        add(
            &card,
            &text(document, "p", "bh-roll-headline", &result.headline)?,
        )?;
        add(&card, &text(document, "p", "bh-quiet", "Watch the table.")?)?;
        return Ok(card);
    }
    if let Some(good) = result.favourable {
        card.set_attribute("data-good", if good { "true" } else { "false" })?;
    }
    add(
        &card,
        &text(document, "p", "bh-roll-headline", &result.headline)?,
    )?;
    add(&card, &text(document, "p", "bh-roll-sum", &result.sum)?)?;
    if let Some(need) = &result.need {
        add(&card, &text(document, "p", "bh-roll-need", need)?)?;
    }
    if let Some(outcome) = &result.outcome {
        add(&card, &text(document, "p", "bh-roll-outcome", outcome)?)?;
    }
    Ok(card)
}

fn notice(document: &Document, class: &str, words: &str) -> Result<Element, JsValue> {
    let notice = text(document, "p", class, words)?;
    notice.set_attribute("role", "status")?;
    Ok(notice)
}

fn banner(document: &Document, words: &str, class: &str) -> Result<Element, JsValue> {
    let banner = element(document, "div", class)?;
    add(&banner, &text(document, "h2", "bh-banner-words", words)?)?;
    Ok(banner)
}

fn take_control(
    document: &Document,
    view: &HandView,
    sheet: &HeroSheet,
    feed_before: Option<u64>,
) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-take")?;
    add(
        &section,
        &text(
            document,
            "p",
            "bh-lead",
            &format!("The table plays {} for now.", sheet.name),
        )?,
    )?;
    let claim = button(document, "bh-btn bh-btn-primary bh-btn-big", DO_CLAIM)?;
    claim.set_text_content(Some(&format!("Play {}", sheet.name)));
    add(&section, &claim)?;
    add(&section, &feed(document, view, FEED_SHOWN, feed_before)?)?;
    Ok(section)
}

/// Another creature acts: whose turn it is and what just happened.
fn elsewhere(
    document: &Document,
    view: &HandView,
    feed_before: Option<u64>,
) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-elsewhere")?;
    let words = match &view.turn {
        Some(turn) => Cow::Owned(format!("{} is acting", turn.name)),
        None => Cow::Borrowed("The battle is starting"),
    };
    let heading = banner(document, &words, "bh-banner")?;
    if let Some(turn) = &view.turn {
        heading.set_attribute("data-side", side_key(turn.side))?;
    }
    add(
        &heading,
        &text(
            document,
            "p",
            "bh-banner-note",
            &format!(
                "Round {}. Your phone lights up when it is your move.",
                view.round
            ),
        )?,
    )?;
    add(&section, &heading)?;
    add(&section, &feed(document, view, FEED_SHOWN, feed_before)?)?;
    Ok(section)
}

/// The battle's opening on the table: the battle is about to begin, and who acts in what order.
fn opening(document: &Document, view: &HandView) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-elsewhere")?;
    let heading = banner(document, "The battle is about to begin", "bh-banner")?;
    add(
        &heading,
        &text(
            document,
            "p",
            "bh-banner-note",
            "Watch the table. Your phone lights up when it is your move.",
        )?,
    )?;
    add(&section, &heading)?;
    if !view.turn_order.is_empty() {
        let list = element(document, "ol", "bh-feed")?;
        list.set_attribute("aria-label", "Turn order")?;
        for entry in &view.turn_order {
            let words = match entry.initiative {
                Some(total) => Cow::Owned(format!("{}, initiative {total}", entry.name)),
                None => Cow::Borrowed(entry.name.as_str()),
            };
            let line = text(document, "li", "bh-feed-line", &words)?;
            line.set_attribute("data-side", side_key(entry.side))?;
            add(&list, &line)?;
        }
        add(&section, &list)?;
    }
    Ok(section)
}

/// The last `shown` feed lines before `before_seq` (if any), newest first.
fn feed(
    document: &Document,
    view: &HandView,
    shown: usize,
    before_seq: Option<u64>,
) -> Result<Element, JsValue> {
    let list = element(document, "ol", "bh-feed")?;
    list.set_attribute("aria-label", "What just happened")?;
    for line in view
        .feed
        .iter()
        .rev()
        .filter(|line| before_seq.is_none_or(|seq| line.seq < seq))
        .take(shown)
    {
        add(&list, &text(document, "li", "bh-feed-line", &line.text)?)?;
    }
    Ok(list)
}

/// The hero's choices: the reaction prompt or "Your turn", what its last choice did, the map, the
/// option groups and End turn.
fn offer_section(
    document: &Document,
    view: &HandView,
    offer: &Offer,
    selected: Option<[u16; 2]>,
    feed_before: Option<u64>,
) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-offer")?;
    section.set_attribute(
        "data-kind",
        match offer.kind {
            OfferKind::Turn => "turn",
            OfferKind::Reaction => "reaction",
        },
    )?;
    let title = match offer.kind {
        OfferKind::Turn => "Your turn",
        OfferKind::Reaction => "Your reaction",
    };
    let heading = banner(document, title, "bh-banner bh-banner-lit")?;
    if let Some(prompt) = &offer.prompt {
        add(&heading, &text(document, "p", "bh-banner-note", prompt)?)?;
    }
    add(&section, &heading)?;
    if offer.kind == OfferKind::Turn {
        add(&section, &jump_bar(document, offer)?)?;
    }
    add(
        &section,
        &feed(document, view, FEED_SHOWN_ON_TURN, feed_before)?,
    )?;
    if let Some(map) = &offer.map {
        add(&section, &map_section(document, map, selected)?)?;
    }
    let mut end_turn = None;
    for group in &offer.groups {
        if group.kind == OptionGroupKind::Turn {
            end_turn = group.options.first();
            continue;
        }
        add(&section, &option_group(document, group)?)?;
    }
    if let Some(option) = end_turn {
        let end = button(document, "bh-btn bh-btn-end bh-btn-big", DO_ACT)?;
        end.set_id("bh-sec-end");
        end.set_attribute("data-option", &option.id.to_string())?;
        end.set_text_content(Some(&option.label));
        add(&section, &end)?;
    }
    Ok(section)
}

fn group_id(kind: OptionGroupKind) -> &'static str {
    match kind {
        OptionGroupKind::Reaction => "bh-sec-reaction",
        OptionGroupKind::Attack => "bh-sec-attack",
        OptionGroupKind::Cast => "bh-sec-cast",
        OptionGroupKind::Action => "bh-sec-action",
        OptionGroupKind::BonusAction => "bh-sec-bonus",
        OptionGroupKind::Feature => "bh-sec-feature",
        OptionGroupKind::Turn => "bh-sec-end",
    }
}

fn group_href(kind: OptionGroupKind) -> &'static str {
    match kind {
        OptionGroupKind::Reaction => "#bh-sec-reaction",
        OptionGroupKind::Attack => "#bh-sec-attack",
        OptionGroupKind::Cast => "#bh-sec-cast",
        OptionGroupKind::Action => "#bh-sec-action",
        OptionGroupKind::BonusAction => "#bh-sec-bonus",
        OptionGroupKind::Feature => "#bh-sec-feature",
        OptionGroupKind::Turn => "#bh-sec-end",
    }
}

fn jump_label(kind: OptionGroupKind) -> &'static str {
    match kind {
        OptionGroupKind::Reaction => "Answer",
        OptionGroupKind::Attack => "Attack",
        OptionGroupKind::Cast => "Spells",
        OptionGroupKind::Action => "Actions",
        OptionGroupKind::BonusAction => "Bonus",
        OptionGroupKind::Feature => "Features",
        OptionGroupKind::Turn => "End",
    }
}

/// Quick-jump strip on the hero's turn so one tap reaches Map, Attack, Spells, Bonus, or End.
fn jump_bar(document: &Document, offer: &Offer) -> Result<Element, JsValue> {
    let nav = element(document, "nav", "bh-jump-bar")?;
    nav.set_attribute("aria-label", "Jump to actions")?;
    if offer.map.is_some() {
        let link = text(document, "a", "bh-jump", "Move")?;
        link.set_attribute("href", "#bh-sec-map")?;
        add(&nav, &link)?;
    }
    let mut has_end = false;
    for group in &offer.groups {
        if group.kind == OptionGroupKind::Turn {
            has_end = !group.options.is_empty();
            continue;
        }
        let link = text(document, "a", "bh-jump", jump_label(group.kind))?;
        link.set_attribute("href", group_href(group.kind))?;
        add(&nav, &link)?;
    }
    if has_end {
        let link = text(document, "a", "bh-jump bh-jump-end", "End")?;
        link.set_attribute("href", "#bh-sec-end")?;
        add(&nav, &link)?;
    }
    Ok(nav)
}

fn group_title(kind: OptionGroupKind) -> &'static str {
    match kind {
        OptionGroupKind::Reaction => "Answer",
        OptionGroupKind::Attack => "Attack",
        OptionGroupKind::Cast => "Cast a spell",
        OptionGroupKind::Action => "Actions",
        OptionGroupKind::BonusAction => "Bonus actions",
        OptionGroupKind::Feature => "Features",
        OptionGroupKind::Turn => "Turn",
    }
}

fn split_target(label: &str) -> Option<(&str, &str)> {
    label
        .rsplit_once(" on ")
        .or_else(|| label.rsplit_once(" at "))
        .filter(|(action, target)| !action.is_empty() && !target.is_empty())
}

fn option_group(document: &Document, group: &OptionGroup) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-group")?;
    section.set_id(group_id(group.kind));
    add(
        &section,
        &text(document, "h2", "bh-group-name", group_title(group.kind))?,
    )?;
    let list = element(document, "div", "bh-options")?;
    let mut index = 0;
    while index < group.options.len() {
        let current = &group.options[index];
        if let Some((prefix, _)) = split_target(&current.label) {
            let mut end = index + 1;
            while end < group.options.len()
                && split_target(&group.options[end].label).is_some_and(|(p, _)| p == prefix)
            {
                end += 1;
            }
            if end - index >= 2 {
                add(
                    &list,
                    &option_bundle(document, prefix, &group.options[index..end])?,
                )?;
                index = end;
                continue;
            }
        }
        add(&list, &option_button(document, current)?)?;
        index += 1;
    }
    add(&section, &list)?;
    Ok(section)
}

fn option_bundle(
    document: &Document,
    title: &str,
    options: &[HandOption],
) -> Result<Element, JsValue> {
    let bundle = element(document, "details", "bh-bundle")?;
    let summary = element(document, "summary", "bh-option bh-bundle-head")?;
    let top = element(document, "span", "bh-bundle-top")?;
    add(&top, &text(document, "span", "bh-option-label", title)?)?;
    add(
        &top,
        &text(
            document,
            "span",
            "bh-bundle-count",
            &format!("{} targets", options.len()),
        )?,
    )?;
    add(&summary, &top)?;
    // Show shared cost tags (spell slot / Bonus Action / charge) on the summary card.
    if let Some(detail) = options.first().and_then(|o| o.detail.as_deref()) {
        let mut cost_parts = detail
            .split(", ")
            .map(str::trim)
            .filter(|part| detail_tone(part) == "cost")
            .peekable();
        if cost_parts.peek().is_some() {
            let tags = element(document, "span", "bh-option-tags")?;
            for part in cost_parts {
                let tag = text(document, "span", "bh-tag", part)?;
                tag.set_attribute("data-tone", "cost")?;
                add(&tags, &tag)?;
            }
            add(&summary, &tags)?;
        }
    }
    add(&bundle, &summary)?;
    let targets = element(document, "div", "bh-bundle-targets")?;
    for option in options {
        let target_name = split_target(&option.label)
            .map(|(_, target)| target)
            .unwrap_or(option.label.as_str());
        let btn = button(document, "bh-target-btn", DO_ACT)?;
        btn.set_attribute("data-option", &option.id.to_string())?;
        add(
            &btn,
            &text(document, "span", "bh-target-name", target_name)?,
        )?;
        if let Some(detail) = &option.detail {
            let mut parts = detail
                .split(", ")
                .map(str::trim)
                .filter(|part| !part.is_empty() && detail_tone(part) != "cost")
                .peekable();
            if parts.peek().is_some() {
                let tags = element(document, "span", "bh-option-tags")?;
                for part in parts {
                    let tag = text(document, "span", "bh-tag", part)?;
                    tag.set_attribute("data-tone", detail_tone(part))?;
                    add(&tags, &tag)?;
                }
                add(&btn, &tags)?;
            }
        }
        add(&targets, &btn)?;
    }
    add(&bundle, &targets)?;
    Ok(bundle)
}

fn detail_tone(part: &str) -> &'static str {
    if part.eq_ignore_ascii_case("advantage") {
        "good"
    } else if part.eq_ignore_ascii_case("disadvantage") {
        "bad"
    } else if part.contains("slot") || part.contains("charge") || part.contains("Bonus Action") {
        "cost"
    } else {
        "info"
    }
}

fn option_button(document: &Document, option: &HandOption) -> Result<Element, JsValue> {
    let button = button(document, "bh-option", DO_ACT)?;
    button.set_attribute("data-option", &option.id.to_string())?;
    add(
        &button,
        &text(document, "span", "bh-option-label", &option.label)?,
    )?;
    if let Some(detail) = &option.detail {
        let tags = element(document, "span", "bh-option-tags")?;
        for raw in detail.split(", ") {
            let part = raw.trim();
            if part.is_empty() {
                continue;
            }
            let tag = text(document, "span", "bh-tag", part)?;
            tag.set_attribute("data-tone", detail_tone(part))?;
            add(&tags, &tag)?;
        }
        add(&button, &tags)?;
    }
    Ok(button)
}

/// The squares around the hero: where a move may end (tap to choose, then confirm), who stands
/// where and what is blocked.
fn map_section(
    document: &Document,
    map: &MoveMap,
    selected: Option<[u16; 2]>,
) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-map-wrap")?;
    section.set_id("bh-sec-map");
    let square_px = MAXIMUM_SQUARE_PX;
    let grid = element(document, "div", "bh-map")?;
    grid.set_attribute(
        "style",
        &format!(
            "grid-template-columns:repeat({},minmax(0,{square_px}px))",
            map.cols
        ),
    )?;
    grid.set_attribute("role", "grid")?;
    grid.set_attribute("aria-label", "Where you can move")?;
    let origin_col = map.origin[0];
    let origin_row = map.origin[1];
    let end_col = origin_col.saturating_add(map.cols);
    let end_row = origin_row.saturating_add(map.rows);
    let cols = usize::from(end_col - origin_col);
    let rows = usize::from(end_row - origin_row);
    let cell_count = cols.saturating_mul(rows);
    let mut step_at: Vec<Option<&MapStep>> = vec![None; cell_count];
    for step in &map.steps {
        if let (Some(dc), Some(dr)) = (
            step.col.checked_sub(origin_col).map(usize::from),
            step.row.checked_sub(origin_row).map(usize::from),
        ) && dc < cols
            && dr < rows
        {
            step_at[dr * cols + dc].get_or_insert(step);
        }
    }
    let mut blocked_at = vec![false; cell_count];
    for &[col, row] in &map.blocked {
        if let (Some(dc), Some(dr)) = (
            col.checked_sub(origin_col).map(usize::from),
            row.checked_sub(origin_row).map(usize::from),
        ) && dc < cols
            && dr < rows
        {
            blocked_at[dr * cols + dc] = true;
        }
    }
    let mut figure_at: Vec<Option<&MapFigure>> = vec![None; cell_count];
    for figure in &map.figures {
        let row_start = figure.row.max(origin_row);
        let row_end = figure.row.saturating_add(figure.squares).min(end_row);
        let col_start = figure.col.max(origin_col);
        let col_end = figure.col.saturating_add(figure.squares).min(end_col);
        for row in row_start..row_end {
            let row_offset = usize::from(row - origin_row) * cols;
            for col in col_start..col_end {
                let idx = row_offset + usize::from(col - origin_col);
                figure_at[idx].get_or_insert(figure);
            }
        }
    }
    for row in origin_row..end_row {
        let row_offset = usize::from(row - origin_row) * cols;
        for col in origin_col..end_col {
            let idx = row_offset + usize::from(col - origin_col);
            add(
                &grid,
                &map_cell(
                    document,
                    col,
                    row,
                    step_at[idx],
                    blocked_at[idx],
                    figure_at[idx],
                    selected,
                )?,
            )?;
        }
    }
    add(&section, &grid)?;
    let chosen = selected.and_then(|[col, row]| {
        if let (Some(dc), Some(dr)) = (
            col.checked_sub(origin_col).map(usize::from),
            row.checked_sub(origin_row).map(usize::from),
        ) && dc < cols
            && dr < rows
        {
            step_at[dr * cols + dc]
        } else {
            map.steps
                .iter()
                .find(|step| step.col == col && step.row == row)
        }
    });
    add(&section, &move_bar(document, map, chosen)?)?;
    let legend = element(document, "div", "bh-map-legend")?;
    legend.set_attribute("aria-hidden", "true")?;
    for (cls, label) in [
        ("bh-leg-dot bh-leg-self", "You"),
        ("bh-leg-dot bh-leg-ally", "Ally"),
        ("bh-leg-dot bh-leg-foe", "Foe"),
        ("bh-leg-dot bh-leg-step", "Reachable"),
    ] {
        let item = element(document, "span", "bh-leg-item")?;
        add(&item, &element(document, "span", cls)?)?;
        add(&item, &text(document, "span", "bh-leg-label", label)?)?;
        add(&legend, &item)?;
    }
    add(&section, &legend)?;
    Ok(section)
}

fn map_cell(
    document: &Document,
    col: u16,
    row: u16,
    step: Option<&MapStep>,
    blocked: bool,
    figure: Option<&MapFigure>,
    selected: Option<[u16; 2]>,
) -> Result<Element, JsValue> {
    let cell = match step {
        Some(step) => {
            let cell = button(document, "bh-cell bh-cell-step", DO_SQUARE)?;
            cell.set_attribute("data-col", &col.to_string())?;
            cell.set_attribute("data-row", &row.to_string())?;
            cell.set_attribute("aria-label", &step.words)?;
            if selected == Some([col, row]) {
                cell.set_attribute("data-selected", "true")?;
            }
            if step.fall_ft.is_some() {
                cell.set_attribute("data-fall", "true")?;
                add(&cell, &text(document, "span", "bh-cell-mark", "!")?)?;
            } else if step.climb_ft > 0 {
                cell.set_attribute("data-climb", "true")?;
                add(
                    &cell,
                    &text(
                        document,
                        "span",
                        "bh-cell-mark",
                        &format!("+{}", step.climb_ft),
                    )?,
                )?;
            }
            cell
        }
        None => element(document, "div", "bh-cell")?,
    };
    if blocked {
        cell.set_attribute("data-blocked", "true")?;
    }
    if let Some(figure) = figure {
        cell.set_attribute("data-side", side_key(figure.side))?;
        if figure.is_self {
            cell.set_attribute("data-self", "true")?;
        }
        if figure.is_down {
            cell.set_attribute("data-down", "true")?;
        }
        if figure.col == col && figure.row == row {
            let token = text(document, "span", "bh-token", initial(&figure.name))?;
            token.set_attribute("title", &figure.name)?;
            add(&cell, &token)?;
        }
    }
    Ok(cell)
}

/// Under the map: the chosen square and its Move button(s), or how to choose one.
fn move_bar(
    document: &Document,
    map: &MoveMap,
    chosen: Option<&MapStep>,
) -> Result<Element, JsValue> {
    let bar = element(document, "div", "bh-move-bar")?;
    let Some(step) = chosen else {
        let words = if map.steps.is_empty() {
            "No movement left."
        } else {
            "Tap a lit square to move there."
        };
        add(&bar, &text(document, "p", "bh-quiet", words)?)?;
        return Ok(bar);
    };
    let go = |option: OptionId, words: &str, class: &str| -> Result<Element, JsValue> {
        let go = button(document, class, DO_ACT)?;
        go.set_attribute("data-option", &option.to_string())?;
        go.set_text_content(Some(words));
        Ok(go)
    };
    add(
        &bar,
        &go(step.option, &step.words, "bh-btn bh-btn-primary")?,
    )?;
    if let Some(drag) = step.drag {
        add(&bar, &go(drag, "Move dragging your grapple", "bh-btn")?)?;
    }
    Ok(bar)
}

fn footer(document: &Document, sheet: &HeroSheet) -> Result<Element, JsValue> {
    let footer = element(document, "footer", "bh-foot")?;
    let embedded = web_sys::window()
        .and_then(|window| window.location().search().ok())
        .is_some_and(|search| search.contains("embedded=1"));
    if !embedded {
        let back = button(document, "bh-link", DO_HEROES)?;
        back.set_text_content(Some("Heroes"));
        add(&footer, &back)?;
    }
    if sheet.controlled {
        let release = button(document, "bh-link", DO_RELEASE)?;
        release.set_text_content(Some(&format!("Let the table play {}", sheet.name)));
        add(&footer, &release)?;
    }
    Ok(footer)
}

/// A full-page message: loading, or why the battle cannot be shown.
pub fn message(document: &Document, title: &str, words: &str) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-message")?;
    add(&section, &text(document, "h1", "bh-pick-title", title)?)?;
    add(&section, &text(document, "p", "bh-quiet", words)?)?;
    Ok(section)
}
