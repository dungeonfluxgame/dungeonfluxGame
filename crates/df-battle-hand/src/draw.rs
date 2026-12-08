//! The hand's elements, built from a [`HandView`]. Words come from the host; the page adds only
//! its own labels. Player and hero text is set as text, never as markup. A tappable element
//! carries `data-do` (what a tap does) and, for an option, `data-option` (the id it sends).
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Element, Node};

use crate::wire::{
    Economy, HandOption, HandPhase, HandSide, HandView, HeroEntry, HeroSheet, MapStep, MoveMap,
    Offer, OfferKind, OptionGroup, OptionGroupKind, OptionId, RollAsk, RollResult,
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
pub fn patch(slot: &Node, fresh: Vec<Node>) -> Result<(), JsValue> {
    let kept = fresh.len();
    for (index, next) in fresh.into_iter().enumerate() {
        match slot.child_nodes().item(index as u32) {
            Some(current) => patch_node(slot, &current, &next)?,
            None => {
                slot.append_child(&next)?;
            }
        }
    }
    while let Some(extra) = slot.child_nodes().item(kept as u32) {
        slot.remove_child(&extra)?;
    }
    Ok(())
}

fn patch_node(parent: &Node, current: &Node, next: &Node) -> Result<(), JsValue> {
    if current.is_equal_node(Some(next)) {
        return Ok(());
    }
    if let (Some(old), Some(new)) = (current.dyn_ref::<Element>(), next.dyn_ref::<Element>())
        && old.tag_name() == new.tag_name()
    {
        let names = |element: &Element| -> Vec<String> {
            element
                .get_attribute_names()
                .iter()
                .filter_map(|name| name.as_string())
                .collect()
        };
        for name in names(old) {
            if !new.has_attribute(&name) {
                old.remove_attribute(&name)?;
            }
        }
        for name in names(new) {
            let value = new.get_attribute(&name).unwrap_or_default();
            if old.get_attribute(&name).as_deref() != Some(value.as_str()) {
                old.set_attribute(&name, &value)?;
            }
        }
        let children = next.child_nodes();
        let fresh = (0..children.length())
            .filter_map(|index| children.item(index))
            .collect();
        return patch(current, fresh);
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
fn initial(name: &str) -> String {
    name.chars().next().map(String::from).unwrap_or_default()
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
    let medallion = text(document, "div", "bh-medallion", &initial(&sheet.name))?;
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
        add(&shields, &stat(document, "Speed", &format!("{speed_ft}"))?)?;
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

/// Spell slots as pips per level, and limited feature uses.
fn reserves(document: &Document, sheet: &HeroSheet) -> Result<Element, JsValue> {
    let list = element(document, "div", "bh-reserves")?;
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
            &text(document, "span", "bh-medallion", &initial(&hero.name))?,
        )?;
        let words = element(document, "span", "bh-hero-words")?;
        add(&words, &text(document, "span", "bh-hero-name", &hero.name)?)?;
        let note = if hero.controlled {
            format!("{} - played by a phone", hero.summary)
        } else {
            hero.summary.clone()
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
    let held;
    let view = match (&sheet.last_roll, roll_shown) {
        (Some(result), false) => {
            held = HandView {
                feed: view
                    .feed
                    .iter()
                    .filter(|line| line.seq < result.seq)
                    .cloned()
                    .collect(),
                ..view.clone()
            };
            &held
        }
        _ => view,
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
        if !sheet.controlled {
            // A claim made now holds for the next battle (a restart keeps claims).
            let claim = button(document, "bh-btn bh-btn-primary bh-btn-big", DO_CLAIM)?;
            claim.set_text_content(Some(&format!("Play {} next battle", sheet.name)));
            add(&body, &claim)?;
        }
        add(&body, &feed(document, view, FEED_SHOWN)?)?;
    } else if view.opening {
        add(&body, &opening(document, view)?)?;
    } else if !sheet.controlled {
        add(&body, &take_control(document, view, sheet)?)?;
    } else if view.reviewing {
        add(
            &body,
            &notice(
                document,
                "bh-notice",
                "The table is reviewing the replay. Your choices return when it plays live.",
            )?,
        )?;
        add(&body, &feed(document, view, FEED_SHOWN)?)?;
    } else if let Some(roll) = &sheet.roll {
        add(&body, &roll_section(document, roll)?)?;
    } else {
        if let Some(result) = &sheet.last_roll {
            add(&body, &roll_result(document, result, roll_shown)?)?;
        }
        match &sheet.offer {
            Some(offer) => add(&body, &offer_section(document, view, offer, selected)?)?,
            None => add(&body, &elsewhere(document, view)?)?,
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
    add(&section, &feed(document, view, FEED_SHOWN)?)?;
    Ok(section)
}

/// Another creature acts: whose turn it is and what just happened.
fn elsewhere(document: &Document, view: &HandView) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-elsewhere")?;
    let words = match &view.turn {
        Some(turn) => format!("{} is acting", turn.name),
        None => "The battle is starting".to_owned(),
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
    add(&section, &feed(document, view, FEED_SHOWN)?)?;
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
                Some(total) => format!("{}, initiative {total}", entry.name),
                None => entry.name.clone(),
            };
            let line = text(document, "li", "bh-feed-line", &words)?;
            line.set_attribute("data-side", side_key(entry.side))?;
            add(&list, &line)?;
        }
        add(&section, &list)?;
    }
    Ok(section)
}

/// The last `shown` feed lines, newest first.
fn feed(document: &Document, view: &HandView, shown: usize) -> Result<Element, JsValue> {
    let list = element(document, "ol", "bh-feed")?;
    list.set_attribute("aria-label", "What just happened")?;
    let first = view.feed.len().saturating_sub(shown);
    for line in view.feed[first..].iter().rev() {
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
    add(&section, &feed(document, view, FEED_SHOWN_ON_TURN)?)?;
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
        end.set_attribute("data-option", &option.id.to_string())?;
        end.set_text_content(Some(&option.label));
        add(&section, &end)?;
    }
    Ok(section)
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

fn option_group(document: &Document, group: &OptionGroup) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-group")?;
    add(
        &section,
        &text(document, "h2", "bh-group-name", group_title(group.kind))?,
    )?;
    let list = element(document, "div", "bh-options")?;
    for option in &group.options {
        add(&list, &option_button(document, option)?)?;
    }
    add(&section, &list)?;
    Ok(section)
}

fn option_button(document: &Document, option: &HandOption) -> Result<Element, JsValue> {
    let button = button(document, "bh-option", DO_ACT)?;
    button.set_attribute("data-option", &option.id.to_string())?;
    add(
        &button,
        &text(document, "span", "bh-option-label", &option.label)?,
    )?;
    if let Some(detail) = &option.detail {
        add(
            &button,
            &text(document, "span", "bh-option-detail", detail)?,
        )?;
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
    for row in map.origin[1]..map.origin[1].saturating_add(map.rows) {
        for col in map.origin[0]..map.origin[0].saturating_add(map.cols) {
            add(&grid, &map_cell(document, map, col, row, selected)?)?;
        }
    }
    add(&section, &grid)?;
    let chosen = selected.and_then(|[col, row]| {
        map.steps
            .iter()
            .find(|step| step.col == col && step.row == row)
    });
    add(&section, &move_bar(document, map, chosen)?)?;
    Ok(section)
}

fn map_cell(
    document: &Document,
    map: &MoveMap,
    col: u16,
    row: u16,
    selected: Option<[u16; 2]>,
) -> Result<Element, JsValue> {
    let figure = map.figures.iter().find(|figure| {
        (figure.col..figure.col.saturating_add(figure.squares)).contains(&col)
            && (figure.row..figure.row.saturating_add(figure.squares)).contains(&row)
    });
    let step = map
        .steps
        .iter()
        .find(|step| step.col == col && step.row == row);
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
    if map.blocked.contains(&[col, row]) {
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
            let token = text(document, "span", "bh-token", &initial(&figure.name))?;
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
    let back = button(document, "bh-link", DO_HEROES)?;
    back.set_text_content(Some("Heroes"));
    add(&footer, &back)?;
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
