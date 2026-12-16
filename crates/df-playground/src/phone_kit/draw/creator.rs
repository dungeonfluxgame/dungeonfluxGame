//! Browser DOM rendering for Character Creator blocks (`pages::build::CreatorBlock`).
//!
//! Turns typed creator presentation models into semantic, touch-first mobile DOM with zero rules
//! logic, zero inline HTML interpolation, and auto-sized textareas (no nested scrolling).

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, set_action, set_style, text_element};
use crate::pages::build::{
    AbilityBadge, AbilityBarMode, AbilityBonusControls, AbilityRow, BACKSTORY_DETAILS_FIELD_ID,
    BACKSTORY_PROMPT_FIELD_ID, BACKSTORY_QUICK_FIELD_ID, BackstoryStudioView, CreatorBlock,
    CreatorChip, CreatorOptionCard, ReviewItem, SkillRow, SkillRowState, VitalCell,
};
use crate::phone_kit::draw::{glyph, shell};
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::page::{Mark, bar_share};
use crate::phone_kit::shell::{ButtonSpec, Pill, PillTone};

/// Renders the persistent 4-step character creation progress bar (`1. Concept -> 2. Look ->
/// 3. Build -> 4. Lobby`) with `Step N of 4` and active/completed states.
pub fn creation_stepper(document: &Document, current_step: u8) -> Result<Element, JsValue> {
    const STEPS: [&str; 4] = ["Concept", "Look", "Build", "Lobby"];
    let clamped = current_step.clamp(1, 4);
    let nav = element(document, "nav", "ph-cr-stepper")?;
    nav.set_attribute("aria-label", "Character creation progress")?;
    nav.set_attribute("data-step", &clamped.to_string())?;
    append(
        &nav,
        &text_element(
            document,
            "span",
            "ph-cr-stepper-count",
            &format!("Step {clamped} of 4"),
        )?,
    )?;
    let list = element(document, "ol", "ph-cr-stepper-steps")?;
    for (index, label) in STEPS.iter().enumerate() {
        let step_num = (index + 1) as u8;
        let state = if step_num < clamped {
            "is-done"
        } else if step_num == clamped {
            "is-active"
        } else {
            "is-upcoming"
        };
        let item = element(document, "li", &format!("ph-cr-stepper-step {state}"))?;
        if step_num == clamped {
            item.set_attribute("aria-current", "step")?;
        }
        let num = if step_num < clamped {
            "✓".to_owned()
        } else {
            step_num.to_string()
        };
        append(&item, &text_element(document, "span", "ph-cr-stepper-num", &num)?)?;
        append(
            &item,
            &text_element(document, "span", "ph-cr-stepper-label", label)?,
        )?;
        append(&list, &item)?;
    }
    append(&nav, &list)?;
    Ok(nav)
}

/// Renders one `CreatorBlock` into its DOM element.
pub fn block(document: &Document, block: &CreatorBlock) -> Result<Element, JsValue> {
    match block {
        CreatorBlock::Stepper { step } => creation_stepper(document, *step),
        CreatorBlock::VitalsBar { items } => vitals_bar(document, items),
        CreatorBlock::IncompleteBar { summary, jumps } => incomplete_bar(document, summary, jumps),
        CreatorBlock::SectionHead {
            title,
            badge,
            hint,
            sticky,
            progress_percent,
        } => section_head(
            document,
            title,
            badge.as_ref(),
            hint.as_deref(),
            *sticky,
            *progress_percent,
        ),
        CreatorBlock::SegmentBar { label, options } => {
            segment_bar(document, label.as_deref(), options)
        }
        CreatorBlock::ReviewList { items } => review_list(document, items),
        CreatorBlock::DrawerToggle {
            label,
            summary,
            open,
            action,
        } => drawer_toggle(document, label, summary, *open, action),
        CreatorBlock::HeroMenuSheet {
            items,
            close_action,
        } => hero_menu_sheet(document, items, close_action),
        CreatorBlock::AbilityBar { mode, swap_note } => {
            ability_bar(document, mode, swap_note.as_deref())
        }
        CreatorBlock::AbilityMatrix { rows } => ability_matrix(document, rows),
        CreatorBlock::SkillList { rows } => skill_list(document, rows),
        CreatorBlock::OptionCards { cards } => option_cards(document, cards),
        CreatorBlock::BackgroundStory {
            title,
            story,
            backstory_action,
        } => background_story(document, title, story, backstory_action),
        CreatorBlock::BackstoryStudio(studio) => backstory_studio(document, studio),
        CreatorBlock::Banner { tone, text } => banner(document, *tone, text),
    }
}

fn mark_pill(document: &Document, mark: &Mark) -> Result<Element, JsValue> {
    shell::pill(
        document,
        &Pill {
            text: mark.text.clone(),
            tone: mark.tone,
            glyph: None,
        },
    )
}

fn vitals_bar(document: &Document, items: &[VitalCell]) -> Result<Element, JsValue> {
    let grid = element(document, "div", "ph-cr-vitals")?;
    for item in items {
        let cell = element(document, "div", "ph-cr-vital")?;
        append(
            &cell,
            &text_element(document, "span", "ph-cr-vital-val", &item.value)?,
        )?;
        append(
            &cell,
            &text_element(document, "span", "ph-cr-vital-lbl", &item.label)?,
        )?;
        append(&grid, &cell)?;
    }
    Ok(grid)
}

fn incomplete_bar(
    document: &Document,
    summary: &str,
    jumps: &[CreatorChip],
) -> Result<Element, JsValue> {
    let wrap = element(document, "section", "ph-cr-incomplete")?;
    wrap.set_attribute("role", "status")?;
    append(
        &wrap,
        &text_element(document, "div", "ph-cr-incomplete-text", summary)?,
    )?;
    if !jumps.is_empty() {
        let row = element(document, "div", "ph-cr-jump-row")?;
        for chip in jumps {
            let btn = text_element(document, "button", "ph-cr-jump-chip", &chip.label)?;
            btn.set_attribute("type", "button")?;
            if let Some(action) = &chip.action {
                set_action(&btn, action)?;
            }
            append(&row, &btn)?;
        }
        append(&wrap, &row)?;
    }
    Ok(wrap)
}

fn section_head(
    document: &Document,
    title: &str,
    badge: Option<&Mark>,
    hint: Option<&str>,
    sticky: bool,
    progress_percent: Option<u8>,
) -> Result<Element, JsValue> {
    let cls = if sticky {
        "ph-cr-sec ph-cr-sec-sticky"
    } else {
        "ph-cr-sec"
    };
    let wrap = element(document, "header", cls)?;
    let top = element(document, "div", "ph-cr-sec-top")?;
    append(
        &top,
        &text_element(document, "h3", "ph-cr-sec-title", title)?,
    )?;
    if let Some(badge) = badge {
        append(&top, &mark_pill(document, badge)?)?;
    }
    append(&wrap, &top)?;
    if let Some(percent) = progress_percent {
        let track = element(document, "div", "ph-cr-progress")?;
        let fill = element(document, "div", "ph-cr-progress-fill")?;
        set_style(&fill, &format!("width:{}%", bar_share(percent)))?;
        append(&track, &fill)?;
        append(&wrap, &track)?;
    }
    if let Some(hint) = hint {
        append(&wrap, &text_element(document, "p", "ph-cr-sec-hint", hint)?)?;
    }
    Ok(wrap)
}

fn segment_bar(
    document: &Document,
    label: Option<&str>,
    options: &[CreatorChip],
) -> Result<Element, JsValue> {
    let wrap = element(document, "div", "ph-cr-seg-wrap")?;
    if let Some(label) = label {
        append(
            &wrap,
            &text_element(document, "span", "ph-cr-seg-label", label)?,
        )?;
    }
    let bar = element(document, "div", "ph-cr-seg")?;
    bar.set_attribute("role", "group")?;
    if let Some(label) = label {
        bar.set_attribute("aria-label", label)?;
    }
    for opt in options {
        let cls = if opt.active {
            "ph-cr-seg-btn ph-cr-seg-btn-on"
        } else {
            "ph-cr-seg-btn"
        };
        let btn = text_element(document, "button", cls, &opt.label)?;
        btn.set_attribute("type", "button")?;
        btn.set_attribute("aria-pressed", if opt.active { "true" } else { "false" })?;
        if let Some(action) = &opt.action {
            set_action(&btn, action)?;
        }
        append(&bar, &btn)?;
    }
    append(&wrap, &bar)?;
    Ok(wrap)
}

fn review_list(document: &Document, items: &[ReviewItem]) -> Result<Element, JsValue> {
    let list = element(document, "div", "ph-cr-review-list")?;
    for item in items {
        let btn = element(document, "button", "ph-cr-review-row")?;
        btn.set_attribute("type", "button")?;
        set_action(&btn, &item.action)?;

        let main = element(document, "div", "ph-cr-review-main")?;
        let head = element(document, "div", "ph-cr-review-head")?;
        append(
            &head,
            &text_element(document, "span", "ph-cr-review-title", &item.title)?,
        )?;
        if let Some(badge) = &item.badge {
            append(&head, &mark_pill(document, badge)?)?;
        }
        append(&main, &head)?;

        if !item.abilities.is_empty() {
            append(&main, &ability_strip(document, &item.abilities)?)?;
        } else if let Some(summary) = &item.summary {
            append(
                &main,
                &text_element(document, "div", "ph-cr-review-summary", summary)?,
            )?;
        }
        append(&btn, &main)?;
        append(
            &btn,
            &glyph(document, PhoneGlyph::ChevronRight, "ph-row-chevron")?,
        )?;
        append(&list, &btn)?;
    }
    Ok(list)
}

fn ability_strip(document: &Document, abilities: &[AbilityBadge]) -> Result<Element, JsValue> {
    let strip = element(document, "div", "ph-cr-ab-strip")?;
    for ab in abilities {
        let cls = if ab.key_for_class {
            "ph-cr-ab-cell ph-cr-ab-key"
        } else {
            "ph-cr-ab-cell"
        };
        let cell = element(document, "span", cls)?;
        append(
            &cell,
            &text_element(document, "span", "ph-cr-ab-k", &ab.short)?,
        )?;
        append(
            &cell,
            &text_element(document, "span", "ph-cr-ab-s", &ab.score.to_string())?,
        )?;
        append(
            &cell,
            &text_element(document, "span", "ph-cr-ab-m", &ab.modifier)?,
        )?;
        append(&strip, &cell)?;
    }
    Ok(strip)
}

fn drawer_toggle(
    document: &Document,
    label: &str,
    summary: &str,
    open: bool,
    action: &str,
) -> Result<Element, JsValue> {
    let btn = element(
        document,
        "button",
        if open {
            "ph-cr-drawer-toggle ph-cr-drawer-open"
        } else {
            "ph-cr-drawer-toggle"
        },
    )?;
    btn.set_attribute("type", "button")?;
    btn.set_attribute("aria-expanded", if open { "true" } else { "false" })?;
    set_action(&btn, action)?;
    let copy = element(document, "div", "ph-cr-drawer-copy")?;
    append(
        &copy,
        &text_element(document, "span", "ph-cr-drawer-label", label)?,
    )?;
    append(
        &copy,
        &text_element(document, "span", "ph-cr-drawer-sub", summary)?,
    )?;
    append(&btn, &copy)?;
    append(
        &btn,
        &text_element(
            document,
            "span",
            "ph-cr-drawer-state",
            if open { "Hide" } else { "Open" },
        )?,
    )?;
    Ok(btn)
}

fn hero_menu_sheet(
    document: &Document,
    items: &[ButtonSpec],
    close_action: &str,
) -> Result<Element, JsValue> {
    let wrap = element(document, "div", "ph-cr-sheet-wrap")?;
    let scrim = element(document, "div", "ph-cr-sheet-scrim")?;
    set_action(&scrim, close_action)?;
    append(&wrap, &scrim)?;
    let sheet = element(document, "section", "ph-cr-sheet")?;
    sheet.set_attribute("role", "dialog")?;
    sheet.set_attribute("aria-label", "Hero menu")?;
    append(
        &sheet,
        &text_element(document, "div", "ph-cr-sheet-title", "Hero options")?,
    )?;
    let list = element(document, "div", "ph-cr-sheet-list")?;
    for spec in items {
        append(&list, &shell::button(document, spec)?)?;
    }
    append(&sheet, &list)?;
    append(&wrap, &sheet)?;
    Ok(wrap)
}

fn ability_bar(
    document: &Document,
    mode: &AbilityBarMode,
    swap_note: Option<&str>,
) -> Result<Element, JsValue> {
    let wrap = element(document, "section", "ph-cr-ab-bar")?;
    match mode {
        AbilityBarMode::PointBuy {
            spent,
            budget,
            remaining,
            percent,
            status,
        } => {
            let head = element(document, "div", "ph-cr-ab-bar-head")?;
            let text = if *remaining == 0 {
                format!("{spent} / {budget} points spent")
            } else if *remaining > 0 {
                format!("{remaining} / {budget} points left")
            } else {
                format!("{} over {budget}-point budget", -remaining)
            };
            append(
                &head,
                &text_element(document, "span", "ph-cr-ab-bar-title", &text)?,
            )?;
            append(&head, &mark_pill(document, status)?)?;
            append(&wrap, &head)?;
            let track = element(document, "div", "ph-cr-progress")?;
            let fill_cls = if *remaining < 0 {
                "ph-cr-progress-fill ph-cr-progress-warn"
            } else if *remaining == 0 {
                "ph-cr-progress-fill ph-cr-progress-done"
            } else {
                "ph-cr-progress-fill"
            };
            let fill = element(document, "div", fill_cls)?;
            set_style(&fill, &format!("width:{}%", bar_share(*percent)))?;
            append(&track, &fill)?;
            append(&wrap, &track)?;
        }
        AbilityBarMode::StandardArray {
            focused_label,
            pool,
        } => {
            let head = element(document, "div", "ph-cr-ab-bar-head")?;
            append(
                &head,
                &text_element(
                    document,
                    "span",
                    "ph-cr-ab-bar-title",
                    &format!("Assign to {focused_label}"),
                )?,
            )?;
            if let Some(note) = swap_note {
                append(
                    &head,
                    &mark_pill(
                        document,
                        &Mark {
                            text: note.to_owned(),
                            tone: PillTone::Good,
                        },
                    )?,
                )?;
            }
            append(&wrap, &head)?;
            let row = element(document, "div", "ph-cr-pool")?;
            for chip in pool {
                let cls = if chip.active {
                    "ph-cr-pool-chip ph-cr-pool-on"
                } else {
                    "ph-cr-pool-chip"
                };
                let btn = element(document, "button", cls)?;
                btn.set_attribute("type", "button")?;
                if let Some(action) = &chip.action {
                    set_action(&btn, action)?;
                } else {
                    btn.set_attribute("aria-current", "true")?;
                }
                append(
                    &btn,
                    &text_element(document, "span", "ph-cr-pool-val", &chip.label)?,
                )?;
                if let Some(sub) = &chip.sub {
                    append(
                        &btn,
                        &text_element(document, "span", "ph-cr-pool-who", sub)?,
                    )?;
                }
                append(&row, &btn)?;
            }
            append(&wrap, &row)?;
        }
    }
    Ok(wrap)
}

fn ability_matrix(document: &Document, rows: &[AbilityRow]) -> Result<Element, JsValue> {
    let list = element(document, "div", "ph-cr-ab-matrix")?;
    for row in rows {
        let mut cls = String::from("ph-cr-ab-row");
        if row.key_for_class {
            cls.push_str(" ph-cr-ab-row-key");
        }
        if row.focused {
            cls.push_str(" ph-cr-ab-row-focused");
        }
        let line = element(document, "div", &cls)?;

        // Left identity & live host-derived Base -> +Bonus -> Final (Mod).
        let info = if let Some(action) = &row.focus_action {
            let btn = element(document, "button", "ph-cr-ab-info ph-cr-ab-info-tap")?;
            btn.set_attribute("type", "button")?;
            btn.set_attribute("aria-label", &format!("Focus {}", row.name))?;
            set_action(&btn, action)?;
            btn
        } else {
            element(document, "div", "ph-cr-ab-info")?
        };
        let name_row = element(document, "div", "ph-cr-ab-name-row")?;
        let display_name = if row.bonus.is_some() {
            row.short.as_str()
        } else {
            row.name.as_str()
        };
        append(
            &name_row,
            &text_element(document, "span", "ph-cr-ab-name", display_name)?,
        )?;
        if row.key_for_class {
            append(
                &name_row,
                &text_element(document, "span", "ph-cr-key-tag", "KEY")?,
            )?;
        }
        append(&info, &name_row)?;
        append(
            &info,
            &text_element(document, "div", "ph-cr-ab-formula", &row.formula)?,
        )?;
        append(&line, &info)?;

        // Inline background bonus toggles on eligible rows only.
        if let Some(bonus) = &row.bonus {
            append(&line, &bonus_controls(document, &row.name, bonus)?)?;
        }

        // Right stepper controls (- [base] +) with >= 44x44 targets.
        let stepper = element(document, "div", "ph-cr-stepper")?;
        let dec = element(document, "button", "ph-cr-step-btn")?;
        dec.set_attribute("type", "button")?;
        dec.set_attribute("aria-label", &format!("Lower {}", row.name))?;
        if let Some(action) = &row.dec_action {
            set_action(&dec, action)?;
        } else {
            dec.set_attribute("disabled", "")?;
        }
        append(
            &dec,
            &text_element(document, "span", "ph-cr-step-sym", "−")?,
        )?;
        append(&stepper, &dec)?;

        append(
            &stepper,
            &text_element(document, "span", "ph-cr-step-val", &row.base_score)?,
        )?;

        let inc = element(document, "button", "ph-cr-step-btn")?;
        inc.set_attribute("type", "button")?;
        inc.set_attribute("aria-label", &format!("Raise {}", row.name))?;
        if let Some(action) = &row.inc_action {
            set_action(&inc, action)?;
        } else {
            inc.set_attribute("disabled", "")?;
        }
        append(
            &inc,
            &text_element(document, "span", "ph-cr-step-sym", "+")?,
        )?;
        if let Some(cost) = &row.inc_cost {
            append(
                &inc,
                &text_element(document, "span", "ph-cr-step-cost", cost)?,
            )?;
        }
        append(&stepper, &inc)?;
        append(&line, &stepper)?;

        append(&list, &line)?;
    }
    Ok(list)
}

fn bonus_controls(
    document: &Document,
    ability_name: &str,
    bonus: &AbilityBonusControls,
) -> Result<Element, JsValue> {
    let wrap = element(document, "div", "ph-cr-bonus-group")?;
    if bonus.static_one {
        append(
            &wrap,
            &text_element(document, "span", "ph-cr-bonus-static", "+1")?,
        )?;
        return Ok(wrap);
    }
    for (label, active, action) in [
        ("+2", bonus.two_active, bonus.two_action.as_deref()),
        ("+1", bonus.one_active, bonus.one_action.as_deref()),
    ] {
        let cls = if active {
            "ph-cr-bonus-btn ph-cr-bonus-on"
        } else {
            "ph-cr-bonus-btn"
        };
        let btn = text_element(document, "button", cls, label)?;
        btn.set_attribute("type", "button")?;
        btn.set_attribute("aria-pressed", if active { "true" } else { "false" })?;
        btn.set_attribute(
            "aria-label",
            &format!("{label} background bonus for {ability_name}"),
        )?;
        if let Some(action) = action {
            set_action(&btn, action)?;
        }
        append(&wrap, &btn)?;
    }
    Ok(wrap)
}

fn skill_list(document: &Document, rows: &[SkillRow]) -> Result<Element, JsValue> {
    let list = element(document, "div", "ph-cr-skill-list")?;
    for row in rows {
        let state_cls = match row.state {
            SkillRowState::Available => "ph-cr-skill-avail",
            SkillRowState::Picked => "ph-cr-skill-picked",
            SkillRowState::Granted => "ph-cr-skill-granted",
            SkillRowState::Locked => "ph-cr-skill-locked",
        };
        let multi = row.detail.is_some();
        let cls = if multi {
            format!("ph-cr-skill-row ph-cr-skill-multi {state_cls}")
        } else {
            format!("ph-cr-skill-row {state_cls}")
        };
        let line = if let Some(action) = &row.action {
            let btn = element(document, "button", &cls)?;
            btn.set_attribute("type", "button")?;
            btn.set_attribute(
                "aria-pressed",
                if row.state == SkillRowState::Picked {
                    "true"
                } else {
                    "false"
                },
            )?;
            set_action(&btn, action)?;
            btn
        } else {
            element(document, "div", &cls)?
        };

        let left = element(document, "div", "ph-cr-skill-left")?;
        let head = element(document, "div", "ph-cr-skill-head")?;
        append(
            &head,
            &text_element(document, "span", "ph-cr-skill-title", &row.title)?,
        )?;
        if let Some(ability) = &row.ability {
            append(
                &head,
                &text_element(document, "span", "ph-cr-skill-ab", ability)?,
            )?;
        }
        append(&left, &head)?;
        if let Some(detail) = &row.detail {
            append(
                &left,
                &text_element(document, "div", "ph-cr-skill-detail", detail)?,
            )?;
        }
        append(&line, &left)?;

        let right = element(document, "div", "ph-cr-skill-right")?;
        if let Some(modifier) = &row.modifier {
            let mod_cls = match row.state {
                SkillRowState::Picked | SkillRowState::Granted => {
                    "ph-cr-skill-mod ph-cr-skill-mod-on"
                }
                _ => "ph-cr-skill-mod",
            };
            append(&right, &text_element(document, "span", mod_cls, modifier)?)?;
        }
        if let Some(badge) = &row.badge {
            append(&right, &mark_pill(document, badge)?)?;
        }
        append(&line, &right)?;
        append(&list, &line)?;
    }
    Ok(list)
}

fn option_cards(document: &Document, cards: &[CreatorOptionCard]) -> Result<Element, JsValue> {
    let list = element(document, "div", "ph-cr-opts")?;
    for card in cards {
        let cls = if card.selected {
            "ph-cr-opt ph-cr-opt-on"
        } else {
            "ph-cr-opt"
        };
        let btn = element(document, "button", cls)?;
        btn.set_attribute("type", "button")?;
        btn.set_attribute("aria-pressed", if card.selected { "true" } else { "false" })?;
        if let Some(action) = &card.action {
            set_action(&btn, action)?;
        }
        let head = element(document, "div", "ph-cr-opt-head")?;
        append(
            &head,
            &text_element(document, "span", "ph-cr-opt-title", &card.title)?,
        )?;
        if let Some(badge) = &card.badge {
            append(&head, &mark_pill(document, badge)?)?;
        }
        append(&btn, &head)?;
        if let Some(body) = &card.body {
            append(&btn, &text_element(document, "p", "ph-cr-opt-body", body)?)?;
        }
        if !card.tags.is_empty() {
            let tags = element(document, "div", "ph-cr-opt-tags")?;
            for tag in &card.tags {
                append(&tags, &text_element(document, "span", "ph-cr-tag", tag)?)?;
            }
            append(&btn, &tags)?;
        }
        append(&list, &btn)?;
    }
    Ok(list)
}

fn background_story(
    document: &Document,
    title: &str,
    story: &str,
    backstory_action: &str,
) -> Result<Element, JsValue> {
    let card = element(document, "section", "ph-cr-bg-story")?;
    let head = element(document, "div", "ph-cr-bg-story-head")?;
    append(
        &head,
        &text_element(document, "h3", "ph-cr-sec-title", title)?,
    )?;
    let link = text_element(document, "button", "ph-cr-inline-btn", "Write backstory ›")?;
    link.set_attribute("type", "button")?;
    set_action(&link, backstory_action)?;
    append(&head, &link)?;
    append(&card, &head)?;
    append(
        &card,
        &text_element(document, "p", "ph-cr-bg-story-text", story)?,
    )?;
    Ok(card)
}

/// Estimates wrapped line count at 360px phone width (~30 chars/line at 15px sans) so textareas
/// render at full content height with zero nested scrollbars (`nestedScrollFields == 0`).
fn textarea_rows(text: &str, min_rows: usize) -> usize {
    const CHARS_PER_LINE: usize = 29;
    let counted: usize = text
        .split('\n')
        .map(|line| {
            let chars = line.chars().count();
            if chars == 0 {
                1
            } else {
                chars.div_ceil(CHARS_PER_LINE)
            }
        })
        .sum();
    counted.max(min_rows) + 1
}

fn backstory_studio(document: &Document, studio: &BackstoryStudioView) -> Result<Element, JsValue> {
    let wrap = element(document, "div", "ph-cr-bs")?;

    // Compact 1-line background chip + unsaved/saved indicator.
    if studio.background_chip.is_some() || studio.unsaved || studio.saved {
        let meta = element(document, "div", "ph-cr-bs-meta")?;
        if let Some(chip) = &studio.background_chip {
            append(&meta, &text_element(document, "span", "ph-cr-bs-bg", chip)?)?;
        }
        if studio.unsaved {
            append(
                &meta,
                &mark_pill(
                    document,
                    &Mark {
                        text: "Unsaved".to_owned(),
                        tone: PillTone::Warn,
                    },
                )?,
            )?;
        } else if studio.saved {
            append(
                &meta,
                &mark_pill(
                    document,
                    &Mark {
                        text: "Saved".to_owned(),
                        tone: PillTone::Good,
                    },
                )?,
            )?;
        }
        append(&wrap, &meta)?;
    }

    // Layer 1: Quick-Hit Summary + inline Generate/Reroll + 1-tap inspiration sparks.
    let quick_card = element(document, "section", "ph-cr-bs-card")?;
    let quick_head = element(document, "div", "ph-cr-bs-card-head")?;
    append(
        &quick_head,
        &text_element(document, "h3", "ph-cr-sec-title", "Quick-hit intro")?,
    )?;
    let gen_btn = text_element(
        document,
        "button",
        "ph-cr-inline-btn",
        &studio.generate_label,
    )?;
    gen_btn.set_attribute("type", "button")?;
    set_action(&gen_btn, &studio.generate_action)?;
    if !studio.generate_enabled {
        gen_btn.set_attribute("disabled", "")?;
    }
    append(&quick_head, &gen_btn)?;
    append(&quick_card, &quick_head)?;

    let quick_area = element(document, "textarea", "ph-cr-textarea")?;
    quick_area.set_attribute("id", BACKSTORY_QUICK_FIELD_ID)?;
    quick_area.set_attribute("aria-label", "Quick-hit intro")?;
    quick_area.set_attribute("placeholder", "2-3 sentences introducing your hero.")?;
    quick_area.set_attribute("rows", &textarea_rows(&studio.quick_value, 2).to_string())?;
    quick_area.set_text_content(Some(&studio.quick_value));
    append(&quick_card, &quick_area)?;

    // Storyteller Assist sparks + optional steering twist.
    if !studio.sparks.is_empty() {
        append(
            &quick_card,
            &text_element(document, "div", "ph-cr-bs-sublabel", "Inspiration sparks")?,
        )?;
        let sparks_row = element(document, "div", "ph-cr-chip-strip")?;
        for spark in &studio.sparks {
            let cls = if spark.active {
                "ph-cr-mini-chip ph-cr-mini-chip-on"
            } else {
                "ph-cr-mini-chip"
            };
            let btn = text_element(document, "button", cls, &spark.label)?;
            btn.set_attribute("type", "button")?;
            if let Some(action) = &spark.action {
                set_action(&btn, action)?;
            }
            append(&sparks_row, &btn)?;
        }
        append(&quick_card, &sparks_row)?;
    }

    let prompt_input = element(document, "input", "ph-cr-input")?;
    prompt_input.set_attribute("type", "text")?;
    prompt_input.set_attribute("id", BACKSTORY_PROMPT_FIELD_ID)?;
    prompt_input.set_attribute("aria-label", "Optional generator twist")?;
    prompt_input.set_attribute("placeholder", "Optional twist for Generate")?;
    prompt_input.set_attribute("value", &studio.prompt_value)?;
    append(&quick_card, &prompt_input)?;
    append(&wrap, &quick_card)?;

    // Layer 2: Full Backstory Notes with persistent Origin / Bond / Flaw / Goal cue chips.
    let notes_card = element(document, "section", "ph-cr-bs-card")?;
    append(
        &notes_card,
        &text_element(document, "h3", "ph-cr-sec-title", "Full notes")?,
    )?;
    let cues_row = element(document, "div", "ph-cr-cue-row")?;
    for cue in &studio.cues {
        let cls = if cue.active {
            "ph-cr-cue-chip ph-cr-cue-on"
        } else {
            "ph-cr-cue-chip"
        };
        let btn = text_element(document, "button", cls, &cue.label)?;
        btn.set_attribute("type", "button")?;
        if let Some(action) = &cue.action {
            set_action(&btn, action)?;
        }
        append(&cues_row, &btn)?;
    }
    append(&notes_card, &cues_row)?;

    let details_area = element(document, "textarea", "ph-cr-textarea")?;
    details_area.set_attribute("id", BACKSTORY_DETAILS_FIELD_ID)?;
    details_area.set_attribute("aria-label", "Full backstory notes")?;
    details_area.set_attribute("placeholder", "Origin, bond, flaw, and goal.")?;
    details_area.set_attribute("rows", &textarea_rows(&studio.details_value, 3).to_string())?;
    details_area.set_text_content(Some(&studio.details_value));
    append(&notes_card, &details_area)?;
    append(&wrap, &notes_card)?;

    // Compact campaign diff strip (when campaign edits differ from base hero).
    if let Some(diff) = &studio.campaign_diff {
        let card = element(document, "section", "ph-cr-diff")?;
        append(
            &card,
            &text_element(document, "div", "ph-cr-diff-text", &diff.summary)?,
        )?;
        let actions = element(document, "div", "ph-cr-diff-actions")?;
        for (label, action) in [
            ("Reset to base", &diff.reset_action),
            ("Keep as base", &diff.promote_action),
        ] {
            let btn = text_element(
                document,
                "button",
                "ph-btn ph-btn-secondary ph-cr-diff-btn",
                label,
            )?;
            btn.set_attribute("type", "button")?;
            set_action(&btn, action)?;
            if !diff.enabled {
                btn.set_attribute("disabled", "")?;
            }
            append(&actions, &btn)?;
        }
        append(&card, &actions)?;
        append(&wrap, &card)?;
    }

    Ok(wrap)
}

fn banner(document: &Document, tone: PillTone, text: &str) -> Result<Element, JsValue> {
    let wrap = element(
        document,
        "div",
        &format!("ph-cr-banner ph-cr-banner-{}", tone.key()),
    )?;
    wrap.set_attribute("role", "status")?;
    append(&wrap, &text_element(document, "span", "", text)?)?;
    Ok(wrap)
}
