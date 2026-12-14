//! The hand's elements, built from a [`HandView`]. Words come from the host and [`crate::present`].
//! Player and hero text is set as text, never as markup. A tappable element carries `data-do`
//! (what a tap does) and, for an option, `data-option` (the id it sends).
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Element, Node};

use crate::present::{self, BannerCopy, GroupEntry, OptionTag, PresentedBundle, PresentedOption};
use crate::wire::{
    Economy, HandPhase, HandSide, HandView, HeroEntry, HeroSheet, MapFigure, MapStep, MoveMap,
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
/// Advances an active gauntlet to its next wave after a hero victory.
pub const DO_NEXT_WAVE: &str = "next-wave";
/// Prompts for End Turn confirmation when Action or Bonus Action remain unspent.
pub const DO_END_ASK: &str = "end-ask";
/// Dismisses the inline End Turn confirmation prompt.
pub const DO_END_CANCEL: &str = "end-cancel";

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

/// Renders a circular hero portrait medallion when `portrait_url` is supplied (`ALPHA-153`),
/// falling back cleanly to the single-initial medallion otherwise.
fn medallion(
    document: &Document,
    tag: &str,
    name: &str,
    portrait_url: Option<&str>,
) -> Result<Element, JsValue> {
    if let Some(url) = portrait_url.filter(|url| url.starts_with('/')) {
        let holder = element(document, tag, "bh-medallion bh-medallion-portrait")?;
        holder.set_attribute("aria-hidden", "true")?;
        let image = element(document, "img", "bh-portrait-img")?;
        image.set_attribute("src", &crate::fetch::scoped(url))?;
        image.set_attribute("alt", "")?;
        image.set_attribute("decoding", "async")?;
        add(&holder, &image)?;
        return Ok(holder);
    }
    let holder = text(document, tag, "bh-medallion", initial(name))?;
    holder.set_attribute("aria-hidden", "true")?;
    Ok(holder)
}

/// The header: compact <= 116px hero status pinned above the scrolling combat body, surfacing
/// active conditions (like Poisoned) and concentration right in the pinned bar without slot jargon.
pub fn header(document: &Document, sheet: &HeroSheet) -> Result<Element, JsValue> {
    let head = element(document, "header", "bh-head")?;
    let top = element(document, "div", "bh-head-top")?;
    let portrait_url = sheet
        .visual
        .as_ref()
        .and_then(|visual| visual.portrait_url.as_deref());
    add(
        &top,
        &medallion(document, "div", &sheet.name, portrait_url)?,
    )?;
    let who = element(document, "div", "bh-who")?;
    add(&who, &text(document, "h1", "bh-name", &sheet.name)?)?;
    let meta = element(document, "div", "bh-head-meta")?;
    if !sheet.summary.trim().is_empty() {
        add(
            &meta,
            &text(document, "span", "bh-summary", sheet.summary.trim())?,
        )?;
    }
    if let Some(saves) = sheet.death_saves {
        add(
            &meta,
            &text(
                document,
                "span",
                "bh-head-badge bh-head-badge-danger",
                &format!("Dying {}/{}", saves.successes, saves.failures),
            )?,
        )?;
    }
    for condition in &sheet.conditions {
        add(
            &meta,
            &text(
                document,
                "span",
                "bh-head-badge bh-head-badge-warn",
                condition,
            )?,
        )?;
    }
    if let Some(spell) = sheet.concentration.as_deref().filter(|s| !s.is_empty()) {
        add(
            &meta,
            &text(
                document,
                "span",
                "bh-head-badge bh-head-badge-focus",
                &format!("Focus: {spell}"),
            )?,
        )?;
    }
    add(&who, &meta)?;
    add(&top, &who)?;
    let shields = element(document, "div", "bh-shields")?;
    if let Some(armor_class) = sheet.armor_class {
        add(&shields, &stat(document, "AC", &armor_class.to_string())?)?;
    }
    if let Some(speed) = present::speed_shield(sheet) {
        add(&shields, &stat(document, "Speed", &speed)?)?;
    }
    if shields.child_element_count() > 0 {
        add(&top, &shields)?;
    }
    add(&head, &top)?;
    add(
        &head,
        &health(document, sheet.hit_points, sheet.maximum, sheet.temporary)?,
    )?;
    if sheet.controlled {
        add(&head, &economy(document, &sheet.economy, sheet.speed_ft)?)?;
    }
    Ok(head)
}

/// Collapsible spell-slot and class-feature reserve drawer inside the scrolling body (conditions
/// and concentration live in the pinned header, never duplicated here).
fn status_drawer(document: &Document, sheet: &HeroSheet) -> Result<Option<Element>, JsValue> {
    let has_reserves = !sheet.slots.is_empty() || !sheet.uses.is_empty();
    if !has_reserves {
        return Ok(None);
    }
    let drawer = element(document, "details", "bh-slots-drawer")?;
    let summary = element(document, "summary", "bh-slots-summary")?;
    let mut labels = vec!["Spell slots & uses".to_owned()];
    let slot_chips: Vec<String> = sheet
        .slots
        .iter()
        .filter(|slot| slot.maximum > 0)
        .map(|slot| format!("Lv{} {}/{}", slot.level, slot.left, slot.maximum))
        .collect();
    if !slot_chips.is_empty() {
        labels.push(slot_chips.join(" \u{00b7} "));
    }
    add(
        &summary,
        &text(
            document,
            "span",
            "bh-slots-label",
            &labels.join(" \u{00b7} "),
        )?,
    )?;
    add(&drawer, &summary)?;
    let inner = element(document, "div", "bh-slots-expanded")?;
    add(&inner, &reserves(document, sheet)?)?;
    add(&drawer, &inner)?;
    Ok(Some(drawer))
}

fn stat(document: &Document, name: &str, value: &str) -> Result<Element, JsValue> {
    let stat = element(document, "div", "bh-stat")?;
    add(&stat, &text(document, "span", "bh-stat-value", value)?)?;
    add(&stat, &text(document, "span", "bh-stat-name", name)?)?;
    Ok(stat)
}

/// The turn's resources: Action, Bonus, Reaction readiness and movement left in feet.
fn economy(
    document: &Document,
    economy: &Economy,
    speed_ft: Option<i64>,
) -> Result<Element, JsValue> {
    let row = element(document, "div", "bh-economy")?;
    row.set_attribute("aria-label", "Turn resources remaining")?;
    for chip in present::economy_chips(economy, speed_ft) {
        let class = if chip.is_move {
            "bh-coin bh-coin-move"
        } else {
            "bh-coin"
        };
        let coin = element(document, "div", class)?;
        coin.set_attribute("data-spent", if chip.spent { "true" } else { "false" })?;
        coin.set_attribute("aria-label", &chip.aria_label)?;
        add(&coin, &text(document, "span", "bh-coin-name", chip.name)?)?;
        add(&coin, &text(document, "span", "bh-coin-face", &chip.state)?)?;
        add(&row, &coin)?;
    }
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
            &text(document, "span", "bh-slots-label", "Spell slots")?,
        )?;
        let chips = element(document, "span", "bh-slots-chips")?;
        for slot in &sheet.slots {
            let chip = text(
                document,
                "span",
                "bh-slot-chip",
                &format!("Lv {}: {}", slot.level, slot.left),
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
            "Tap a hero to control their turns and roll their dice from this phone.",
        )?,
    )?;
    if heroes.is_empty() {
        add(
            &section,
            &text(document, "p", "bh-quiet", "This battle has no heroes yet.")?,
        )?;
    }
    for hero in heroes {
        let copy = present::hero_card_copy(hero);
        let card = button(document, "bh-hero-card", DO_HERO)?;
        card.set_attribute("data-hero", &hero.id)?;
        let portrait_url = hero
            .visual
            .as_ref()
            .and_then(|visual| visual.portrait_url.as_deref());
        add(
            &card,
            &medallion(document, "span", &hero.name, portrait_url)?,
        )?;
        let words = element(document, "span", "bh-hero-words")?;
        add(&words, &text(document, "span", "bh-hero-name", &hero.name)?)?;
        let meta = element(document, "span", "bh-hero-meta")?;
        add(
            &meta,
            &text(document, "span", "bh-hero-note", &copy.summary)?,
        )?;
        let status = text(document, "span", "bh-hero-status", copy.status)?;
        status.set_attribute(
            "data-claimed",
            if copy.controlled { "true" } else { "false" },
        )?;
        add(&meta, &status)?;
        add(&words, &meta)?;
        add(&card, &words)?;
        let health = text(document, "span", "bh-hero-hp", &copy.hp_text)?;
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
    confirming_end: bool,
) -> Result<Element, JsValue> {
    // While the table still throws the newest roll, its lines wait too. Once shown in the roll
    // card, exclude that exact seq from the feed right below so it is not repeated twice.
    let feed_before = match (&sheet.last_roll, roll_shown) {
        (Some(result), false) => Some(result.seq),
        _ => None,
    };
    let feed_exclude = match (&sheet.last_roll, roll_shown) {
        (Some(result), true) => Some(result.seq),
        _ => None,
    };
    let body = element(document, "main", "bh-body")?;
    if busy {
        body.set_attribute("data-busy", "true")?;
    }
    if view.phase == HandPhase::Ended {
        let ended = present::ended_banner(view);
        add(
            &body,
            &banner_from_copy(document, &ended, "bh-banner bh-banner-end")?,
        )?;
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
                        "Wave {} of {} \u{00b7} Boss: {}",
                        next.wave_number, next.total_waves, next.boss_name
                    ),
                )?,
            )?;
            add(&body, &advance)?;
        }
        if !sheet.controlled {
            // A claim made now holds for the next battle (a restart keeps claims).
            let claim = button(document, "bh-btn bh-btn-primary bh-btn-big", DO_CLAIM)?;
            claim.set_text_content(Some(&format!("Take control of {} next battle", sheet.name)));
            add(&body, &claim)?;
        }
        if let Some(list) = feed(document, view, FEED_SHOWN, feed_before, None)? {
            add(&body, &list)?;
        }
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
                "The table is reviewing the replay. Your controls return when it plays live.",
            )?,
        )?;
        if let Some(list) = feed(document, view, FEED_SHOWN, feed_before, None)? {
            add(&body, &list)?;
        }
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
                    &offer_section(
                        document,
                        view,
                        sheet,
                        offer,
                        selected,
                        feed_before,
                        feed_exclude,
                        confirming_end,
                    )?,
                )?;
            }
            None => add(
                &body,
                &elsewhere(document, view, sheet, feed_before, feed_exclude)?,
            )?,
        }
    }
    add(&body, &footer(document, sheet)?)?;
    Ok(body)
}

/// The dice the hero is asked to roll: purpose heading and one bold roll button.
fn roll_section(document: &Document, roll: &RollAsk) -> Result<Element, JsValue> {
    let prompt = present::roll_prompt(roll);
    let section = element(document, "section", "bh-roll")?;
    let heading = banner(document, &prompt.title, "bh-banner bh-banner-lit")?;
    add(
        &heading,
        &text(document, "p", "bh-banner-note", prompt.note)?,
    )?;
    add(&section, &heading)?;
    let throw = button(
        document,
        "bh-btn bh-btn-primary bh-btn-big bh-btn-roll",
        DO_ROLL,
    )?;
    throw.set_attribute("data-stamp", &roll.stamp.to_string())?;
    throw.set_text_content(Some(&prompt.button_label));
    add(&section, &throw)?;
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
        add(
            &card,
            &text(document, "p", "bh-quiet", "Rolling on the table...")?,
        )?;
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
        let formatted = present::format_roll_need(need);
        add(&card, &text(document, "p", "bh-roll-need", &formatted)?)?;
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

fn banner_from_copy(
    document: &Document,
    copy: &BannerCopy,
    base_class: &str,
) -> Result<Element, JsValue> {
    let class = if copy.lit && !base_class.contains("bh-banner-lit") {
        format!("{base_class} bh-banner-lit")
    } else {
        base_class.to_owned()
    };
    let heading = banner(document, &copy.title, &class)?;
    if let Some(side) = copy.side {
        heading.set_attribute("data-side", side_key(side))?;
    }
    if let Some(note) = &copy.note {
        add(&heading, &text(document, "p", "bh-banner-note", note)?)?;
    }
    Ok(heading)
}

fn take_control(
    document: &Document,
    view: &HandView,
    sheet: &HeroSheet,
    feed_before: Option<u64>,
) -> Result<Element, JsValue> {
    let copy = present::claim_copy(view, sheet);
    let section = element(document, "section", "bh-take")?;
    let card = element(document, "div", "bh-claim-card")?;
    add(&card, &text(document, "h2", "bh-claim-title", &copy.title)?)?;
    add(
        &card,
        &text(document, "p", "bh-claim-detail", &copy.detail)?,
    )?;
    if let Some(status) = &copy.turn_status {
        add(&card, &text(document, "p", "bh-claim-turn", status)?)?;
    }
    let claim = button(
        document,
        "bh-btn bh-btn-primary bh-btn-big bh-btn-stack",
        DO_CLAIM,
    )?;
    add(
        &claim,
        &text(document, "span", "bh-btn-title", &copy.button_title)?,
    )?;
    add(
        &claim,
        &text(document, "span", "bh-btn-sub", copy.button_sub)?,
    )?;
    add(&card, &claim)?;
    add(&section, &card)?;
    if let Some(list) = feed(document, view, FEED_SHOWN, feed_before, None)? {
        add(&section, &list)?;
    }
    Ok(section)
}

/// Another creature acts: whose turn it is and what just happened.
fn elsewhere(
    document: &Document,
    view: &HandView,
    sheet: &HeroSheet,
    feed_before: Option<u64>,
    feed_exclude: Option<u64>,
) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-elsewhere")?;
    let copy = present::waiting_banner(view, sheet);
    add(&section, &banner_from_copy(document, &copy, "bh-banner")?)?;
    if let Some(list) = feed(document, view, FEED_SHOWN, feed_before, feed_exclude)? {
        add(&section, &list)?;
    }
    Ok(section)
}

/// The battle's opening on the table: the battle is about to begin, and who acts in what order.
fn opening(document: &Document, view: &HandView) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-elsewhere")?;
    let heading = banner(document, "Battle about to begin", "bh-banner")?;
    add(
        &heading,
        &text(
            document,
            "p",
            "bh-banner-note",
            "Watch the table — your controls unlock when it is your turn.",
        )?,
    )?;
    add(&section, &heading)?;
    if !view.turn_order.is_empty() {
        let list = element(document, "ol", "bh-feed")?;
        list.set_attribute("aria-label", "Turn order")?;
        for entry in &view.turn_order {
            let words = present::opening_order_line(&entry.name, entry.initiative);
            let line = text(document, "li", "bh-feed-line", &words)?;
            line.set_attribute("data-side", side_key(entry.side))?;
            add(&list, &line)?;
        }
        add(&section, &list)?;
    }
    Ok(section)
}

/// Finds a combatant whose name appears in `text` (checking `turn_order` and `heroes`) and
/// returns `(name, portrait_url)` so feed lines and target cards carry portrait attributions.
fn combatant_portrait<'a>(view: &'a HandView, text: &str) -> Option<(&'a str, Option<&'a str>)> {
    let lower = text.to_ascii_lowercase();
    for entry in &view.turn_order {
        if lower.contains(&entry.name.to_ascii_lowercase()) {
            let url = entry
                .visual
                .as_ref()
                .and_then(|v| v.portrait_url.as_deref());
            return Some((entry.name.as_str(), url));
        }
    }
    for hero in &view.heroes {
        if lower.contains(&hero.name.to_ascii_lowercase()) {
            let url = hero.visual.as_ref().and_then(|v| v.portrait_url.as_deref());
            return Some((hero.name.as_str(), url));
        }
    }
    None
}

/// Compact 24px circular attribution avatar for Battle Hand feed lines, turn order, and targets.
fn mini_medallion(
    document: &Document,
    name: &str,
    portrait_url: Option<&str>,
) -> Result<Element, JsValue> {
    if let Some(url) = portrait_url.filter(|url| url.starts_with('/')) {
        let holder = element(document, "span", "bh-attr-avatar")?;
        holder.set_attribute("aria-hidden", "true")?;
        let image = element(document, "img", "bh-portrait-img")?;
        image.set_attribute("src", &crate::fetch::scoped(url))?;
        image.set_attribute("alt", "")?;
        image.set_attribute("decoding", "async")?;
        add(&holder, &image)?;
        return Ok(holder);
    }
    let holder = text(
        document,
        "span",
        "bh-attr-avatar bh-attr-initial",
        initial(name),
    )?;
    holder.set_attribute("aria-hidden", "true")?;
    Ok(holder)
}

/// The last `shown` deduplicated feed lines before `before_seq` (excluding `exclude_seq`), newest
/// first; returns `None` when no lines remain so empty lists do not leave blank gaps.
fn feed(
    document: &Document,
    view: &HandView,
    shown: usize,
    before_seq: Option<u64>,
    exclude_seq: Option<u64>,
) -> Result<Option<Element>, JsValue> {
    let lines = present::visible_feed(&view.feed, shown, before_seq, exclude_seq);
    if lines.is_empty() {
        return Ok(None);
    }
    let list = element(document, "ol", "bh-feed")?;
    list.set_attribute("aria-label", "Recent combat events")?;
    for line in lines {
        let item = element(document, "li", "bh-feed-line bh-feed-line-attributed")?;
        if let Some((who, url)) = combatant_portrait(view, &line.text) {
            add(&item, &mini_medallion(document, who, url)?)?;
        }
        add(&item, &text(document, "span", "bh-feed-text", &line.text)?)?;
        add(&list, &item)?;
    }
    Ok(Some(list))
}

/// The hero's choices: the reaction prompt or "Your turn", what its last choice did, the map, the
/// option groups and a pinned bottom dock holding the sticky quick-jump strip, contextual commit
/// CTA, and guarded End Turn control.
#[allow(clippy::too_many_arguments, reason = "borrows offer and turn bounds")]
fn offer_section(
    document: &Document,
    view: &HandView,
    sheet: &HeroSheet,
    offer: &Offer,
    selected: Option<[u16; 2]>,
    feed_before: Option<u64>,
    feed_exclude: Option<u64>,
    confirming_end: bool,
) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-offer")?;
    section.set_attribute(
        "data-kind",
        match offer.kind {
            OfferKind::Turn => "turn",
            OfferKind::Reaction => "reaction",
        },
    )?;
    let heading_copy = present::offer_banner(offer, view.round);
    add(
        &section,
        &banner_from_copy(document, &heading_copy, "bh-banner bh-banner-lit")?,
    )?;
    if let Some(drawer) = status_drawer(document, sheet)? {
        add(&section, &drawer)?;
    }
    if let Some(list) = feed(
        document,
        view,
        FEED_SHOWN_ON_TURN,
        feed_before,
        feed_exclude,
    )? {
        add(&section, &list)?;
    }
    if let Some(map) = &offer.map {
        add(
            &section,
            &map_section(document, view, map, selected, sheet.economy.movement_ft)?,
        )?;
    }
    for group in &offer.groups {
        if group.kind == OptionGroupKind::Turn || group.options.is_empty() {
            continue;
        }
        add(
            &section,
            &option_group(document, view, group, sheet.speed_ft)?,
        )?;
    }
    let _ = confirming_end;
    Ok(section)
}

/// The pinned bottom dock mounted outside `.bh-main-slot` so jump controls, contextual Move
/// commit, and guarded End Turn never clip or drift at any scroll offset.
pub fn turn_dock(
    document: &Document,
    view: &HandView,
    sheet: &HeroSheet,
    selected: Option<[u16; 2]>,
    confirming_end: bool,
) -> Result<Option<Element>, JsValue> {
    if !sheet.controlled || view.phase != HandPhase::Running {
        return Ok(None);
    }
    let Some(offer) = sheet
        .offer
        .as_ref()
        .filter(|offer| offer.kind == OfferKind::Turn)
    else {
        return Ok(None);
    };
    let chosen_step = offer.map.as_ref().and_then(|map| {
        selected.and_then(|[col, row]| {
            map.steps
                .iter()
                .find(|step| step.col == col && step.row == row)
        })
    });
    let end_turn = offer
        .groups
        .iter()
        .find(|group| group.kind == OptionGroupKind::Turn)
        .and_then(|group| group.options.first());
    let dock = element(document, "div", "bh-dock")?;
    if let Some(nav) = jump_bar(document, offer)? {
        add(&dock, &nav)?;
    }
    if confirming_end && let Some(option) = end_turn {
        let confirm_bar = element(document, "div", "bh-confirm-bar")?;
        let copy = present::end_turn_copy(&sheet.economy);
        add(
            &confirm_bar,
            &text(document, "p", "bh-confirm-msg", &copy.subtitle)?,
        )?;
        let row = element(document, "div", "bh-confirm-actions")?;
        let cancel = button(document, "bh-dock-secondary", DO_END_CANCEL)?;
        cancel.set_text_content(Some("Keep acting"));
        add(&row, &cancel)?;
        let confirm = button(document, "bh-btn bh-btn-end", DO_ACT)?;
        confirm.set_attribute("data-option", &option.id.to_string())?;
        confirm.set_text_content(Some("Confirm End"));
        add(&row, &confirm)?;
        add(&confirm_bar, &row)?;
        add(&dock, &confirm_bar)?;
    } else {
        let row = element(document, "div", "bh-dock-row")?;
        if let Some(step) = chosen_step {
            let confirm = present::move_confirm_words(step);
            let go = button(document, "bh-btn bh-btn-primary bh-dock-commit", DO_ACT)?;
            go.set_attribute("data-option", &step.option.to_string())?;
            go.set_text_content(Some(&confirm));
            add(&row, &go)?;
        } else {
            let hint = element(document, "div", "bh-dock-hint")?;
            let hint_text = if offer.map.is_some() {
                "Select a move or action above"
            } else {
                "Pick an action above"
            };
            hint.set_text_content(Some(hint_text));
            add(&row, &hint)?;
        }
        if let Some(option) = end_turn {
            let has_unused = sheet.economy.action > 0 || sheet.economy.bonus_action > 0;
            let end = button(
                document,
                "bh-dock-end",
                if has_unused { DO_END_ASK } else { DO_ACT },
            )?;
            end.set_attribute("data-option", &option.id.to_string())?;
            end.set_text_content(Some("End Turn"));
            add(&row, &end)?;
        }
        add(&dock, &row)?;
    }
    Ok(Some(dock))
}

/// Quick-jump strip on the hero's turn so one tap reaches Move, Attacks, Spells, Bonus, or End.
fn jump_bar(document: &Document, offer: &Offer) -> Result<Option<Element>, JsValue> {
    let items = present::jump_destinations(offer);
    if items.is_empty() {
        return Ok(None);
    }
    let nav = element(document, "nav", "bh-jump-bar")?;
    nav.set_attribute("aria-label", "Jump to action section")?;
    for item in items {
        let class = if item.is_end {
            "bh-jump bh-jump-end"
        } else {
            "bh-jump"
        };
        let link = text(document, "a", class, item.label)?;
        link.set_attribute("href", item.href)?;
        add(&nav, &link)?;
    }
    Ok(Some(nav))
}

fn option_group(
    document: &Document,
    view: &HandView,
    group: &OptionGroup,
    speed_ft: Option<i64>,
) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-group")?;
    section.set_id(present::group_id(group.kind));
    add(
        &section,
        &text(
            document,
            "h2",
            "bh-group-name",
            present::group_title(group.kind),
        )?,
    )?;
    let list = element(document, "div", "bh-options")?;
    for entry in present::group_entries(group, speed_ft) {
        match entry {
            GroupEntry::Single(option) => add(&list, &option_button(document, view, &option)?)?,
            GroupEntry::Bundle(bundle) => add(&list, &option_bundle(document, view, &bundle)?)?,
        }
    }
    add(&section, &list)?;
    Ok(section)
}

fn render_tags(document: &Document, tags: &[OptionTag]) -> Result<Option<Element>, JsValue> {
    if tags.is_empty() {
        return Ok(None);
    }
    let row = element(document, "span", "bh-option-tags")?;
    for item in tags {
        let tag = text(document, "span", "bh-tag", &item.text)?;
        tag.set_attribute("data-tone", item.tone.key())?;
        add(&row, &tag)?;
    }
    Ok(Some(row))
}

fn option_bundle(
    document: &Document,
    view: &HandView,
    bundle: &PresentedBundle,
) -> Result<Element, JsValue> {
    let details = element(document, "details", "bh-bundle")?;
    let summary = element(document, "summary", "bh-option bh-bundle-head")?;
    let top = element(document, "span", "bh-bundle-top")?;
    add(
        &top,
        &text(document, "span", "bh-option-label", &bundle.title)?,
    )?;
    add(
        &top,
        &text(document, "span", "bh-bundle-count", &bundle.count_label)?,
    )?;
    add(&summary, &top)?;
    if let Some(subtitle) = &bundle.subtitle {
        add(
            &summary,
            &text(document, "span", "bh-option-sub", subtitle)?,
        )?;
    }
    if let Some(tags) = render_tags(document, &bundle.shared_tags)? {
        add(&summary, &tags)?;
    }
    add(&details, &summary)?;
    let targets = element(document, "div", "bh-bundle-targets")?;
    for target in &bundle.targets {
        let btn = button(document, "bh-target-btn", DO_ACT)?;
        btn.set_attribute("data-option", &target.id.to_string())?;
        let head = element(document, "span", "bh-target-head")?;
        if let Some((who, url)) = combatant_portrait(view, &target.target_name) {
            add(&head, &mini_medallion(document, who, url)?)?;
        }
        add(
            &head,
            &text(document, "span", "bh-target-name", &target.target_name)?,
        )?;
        add(&btn, &head)?;
        if let Some(tags) = render_tags(document, &target.tags)? {
            add(&btn, &tags)?;
        }
        add(&targets, &btn)?;
    }
    add(&details, &targets)?;
    Ok(details)
}

fn option_button(
    document: &Document,
    view: &HandView,
    option: &PresentedOption,
) -> Result<Element, JsValue> {
    let btn = button(document, "bh-option", DO_ACT)?;
    btn.set_attribute("data-option", &option.id.to_string())?;
    if let Some((who, url)) = combatant_portrait(view, &option.title) {
        let head = element(document, "span", "bh-option-head")?;
        add(&head, &mini_medallion(document, who, url)?)?;
        add(
            &head,
            &text(document, "span", "bh-option-label", &option.title)?,
        )?;
        add(&btn, &head)?;
    } else {
        add(
            &btn,
            &text(document, "span", "bh-option-label", &option.title)?,
        )?;
    }
    if let Some(subtitle) = &option.subtitle {
        add(&btn, &text(document, "span", "bh-option-sub", subtitle)?)?;
    }
    if let Some(tags) = render_tags(document, &option.tags)? {
        add(&btn, &tags)?;
    }
    Ok(btn)
}

/// The squares around the hero: where a move may end (tap to choose, then confirm), who stands
/// where and what is blocked.
fn map_section(
    document: &Document,
    view: &HandView,
    map: &MoveMap,
    selected: Option<[u16; 2]>,
    movement_ft: i64,
) -> Result<Element, JsValue> {
    let section = element(document, "section", "bh-map-wrap")?;
    section.set_id("bh-sec-map");
    let head = element(document, "div", "bh-group-head")?;
    add(&head, &text(document, "h2", "bh-group-name", "Move")?)?;
    add(&section, &head)?;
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
                    view,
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
    add(&section, &move_bar(document, map, chosen, movement_ft)?)?;
    let legend = element(document, "div", "bh-map-legend")?;
    legend.set_attribute("aria-hidden", "true")?;
    for (cls, label) in [
        ("bh-leg-dot bh-leg-self", "You"),
        ("bh-leg-dot bh-leg-ally", "Ally"),
        ("bh-leg-dot bh-leg-foe", "Foe"),
        ("bh-leg-dot bh-leg-step", "Reachable"),
        ("bh-leg-dot bh-leg-blocked", "Blocked"),
    ] {
        let item = element(document, "span", "bh-leg-item")?;
        add(&item, &element(document, "span", cls)?)?;
        add(&item, &text(document, "span", "bh-leg-label", label)?)?;
        add(&legend, &item)?;
    }
    add(&section, &legend)?;
    Ok(section)
}

#[allow(clippy::too_many_arguments, reason = "borrows turn and cell state")]
fn map_cell(
    document: &Document,
    view: &HandView,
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
            cell.set_attribute("aria-label", &present::move_confirm_words(step))?;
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
            let portrait_url = combatant_portrait(view, &figure.name).and_then(|(_, url)| url);
            if let Some(url) = portrait_url.filter(|u| u.starts_with('/')) {
                let token = element(document, "span", "bh-token bh-token-portrait")?;
                token.set_attribute("title", &figure.name)?;
                let img = element(document, "img", "bh-token-img")?;
                img.set_attribute("src", &crate::fetch::scoped(url))?;
                img.set_attribute("alt", &figure.name)?;
                img.set_attribute("decoding", "async")?;
                add(&token, &img)?;
                add(&cell, &token)?;
            } else {
                let token = text(document, "span", "bh-token", initial(&figure.name))?;
                token.set_attribute("title", &figure.name)?;
                add(&cell, &token)?;
            }
        }
    }
    Ok(cell)
}

/// Under the map: the chosen square and its Move button(s), or how to choose one.
fn move_bar(
    document: &Document,
    map: &MoveMap,
    chosen: Option<&MapStep>,
    movement_ft: i64,
) -> Result<Element, JsValue> {
    let bar = element(document, "div", "bh-move-bar")?;
    let Some(step) = chosen else {
        let hint = present::move_idle_hint(!map.steps.is_empty(), movement_ft);
        add(&bar, &text(document, "p", "bh-quiet", &hint)?)?;
        return Ok(bar);
    };
    let go = |option: OptionId, words: &str, class: &str| -> Result<Element, JsValue> {
        let go = button(document, class, DO_ACT)?;
        go.set_attribute("data-option", &option.to_string())?;
        go.set_text_content(Some(words));
        Ok(go)
    };
    if let Some(drag) = step.drag {
        let drag_words = present::move_drag_words(step);
        add(&bar, &go(drag, &drag_words, "bh-btn")?)?;
    } else {
        let _ = (map, movement_ft);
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
        back.set_text_content(Some("Switch hero"));
        add(&footer, &back)?;
    }
    if sheet.controlled {
        let release = button(document, "bh-link", DO_RELEASE)?;
        release.set_text_content(Some(&format!("Hand {} back to table AI", sheet.name)));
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
