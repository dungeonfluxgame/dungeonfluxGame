//! The join screens as elements (`seat::screen::JoinScreen`), in the phone kit's regions and look:
//! the header, the status, a scrolling body (the room, the heading, the cards, the name field, the
//! notice) and a dock of buttons low under the thumb. It decides nothing; every tap is the
//! screen's `SeatTap`, carried as `data-action`.

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, set_action, set_style, text_element};
use crate::phone_kit::draw::{act as kit_act, page as kit_page, regions, shell as kit_shell};
use crate::phone_kit::shell::{ButtonSpec, Pill, PillTone};
use crate::seat::play::SeatAct;
use crate::seat::screen::{
    JoinButton, JoinCard, JoinScreen, RoomBanner, SeatTap, Showcase, TableCard,
};
use crate::view::icons::{Icon, icon};
use crate::view::kit::{kit_button, kit_card, kit_icon_button, kit_pill, kit_scrim, photo};

/// The id of the guest's name field, read when Join the table is tapped.
pub const NAME_FIELD_ID: &str = "ph-join-name";

fn room(document: &Document, banner: &RoomBanner) -> Result<Element, JsValue> {
    let card = kit_card(document, "section", "ph-glass ph-join-room", None)?;
    if let Some(image) = photo(
        document,
        "ph-join-room-picture",
        banner.picture.as_deref(),
        &banner.title,
    )? {
        append(&card, &image)?;
    }
    append(
        &card,
        &text_element(document, "h1", "ph-join-room-title", &banner.title)?,
    )?;
    let joined = if banner.players.is_empty() {
        "Nobody has joined yet.".to_owned()
    } else {
        format!("At the table: {}", banner.players.join(", "))
    };
    append(
        &card,
        &text_element(document, "p", "ph-join-room-players", &joined)?,
    )?;
    Ok(card)
}

/// The kit's action card, carrying its tap, with its face in the mark and its pill after the
/// words.
fn card(document: &Document, join: &JoinCard) -> Result<Element, JsValue> {
    let item = kit_act::card(document, &join.card)?;
    set_action(&item, &join.tap.action())?;
    if let (Some(face), Some(mark)) = (
        photo(
            document,
            "ph-join-face",
            join.picture.as_deref(),
            &join.card.label,
        )?,
        item.query_selector(".ph-card-mark")?,
    ) {
        mark.set_class_name("ph-card-mark ph-join-face-mark");
        append(&mark, &face)?;
    }
    if let Some(mark) = &join.mark {
        append(&item, &kit_shell::pill(document, mark)?)?;
    }
    Ok(item)
}

/// The Act page of a seat that plays a character: what the table asks now, why the last answer
/// was not taken, and the suggested lines as cards that send them. Nothing while it asks nothing:
/// the composer says why. The seat's last roll is the full card while the shared screen still
/// shows it (`tv_roll`, the id of the roll it shows) and nothing is asked; otherwise it is one
/// line under the question, which opens the full card on Roll.
pub fn act_block(
    document: &Document,
    act: &SeatAct,
    tv_roll: Option<&str>,
) -> Result<Option<Element>, JsValue> {
    if act.prompt.is_none()
        && act.notice.is_none()
        && act.pending_roll.is_none()
        && act.last_roll.is_none()
    {
        return Ok(None);
    }
    let block = element(document, "section", "ph-seat-ask")?;
    // The roll the storyteller calls for comes first, compacted to a single-row card with caller
    // portrait and shared chamfered brass Roll CTA so >= 3 choices remain above the fold.
    if let Some(call) = &act.pending_roll {
        let caller_hint = act.prompt.as_deref().or(act.notice.as_deref());
        append(&block, &roll_call(document, call, caller_hint)?)?;
    }
    // The seat's last roll: the shared screen's own card, by the same renderer, while it is the
    // moment's; a compact context line ABOVE the question once the table has moved on.
    match &act.last_roll {
        Some(roll) if crate::pages::sheet::roll_card_up(act.prompt.is_some(), roll, tv_roll) => {
            append(&block, &super::roll::phone_card(document, roll)?)?;
        }
        Some(roll) => {
            append(&block, &roll_summary_line(document, roll)?)?;
        }
        None => {}
    }
    // A word from the table rendered as a clean left-accented context line (with portrait when
    // attributed).
    if let Some(notice) = &act.notice {
        if let Some((who, media, crop)) = crate::app::pages::resolve_live_portrait(notice) {
            let avatar = crate::phone_kit::draw::talk::mini_avatar(
                document,
                Some(&media),
                crop,
                &who,
                false,
            )?;
            append(
                &block,
                &kit_pill(
                    document,
                    "div",
                    "ph-scene-note ph-scene-note-attributed",
                    Some(&avatar),
                    "ph-scene-note-copy",
                    notice,
                )?,
            )?;
        } else {
            append(
                &block,
                &text_element(document, "p", "ph-scene-note", notice)?,
            )?;
        }
    }
    let Some(prompt) = &act.prompt else {
        return Ok(Some(block));
    };
    if let Some((who, media, crop)) = crate::app::pages::resolve_live_portrait(prompt) {
        let ask_head = element(document, "div", "ph-ask-head")?;
        append(
            &ask_head,
            &crate::phone_kit::draw::talk::mini_avatar(document, Some(&media), crop, &who, false)?,
        )?;
        append(
            &ask_head,
            &text_element(document, "h2", "ph-join-heading", prompt)?,
        )?;
        append(&block, &ask_head)?;
    } else {
        append(
            &block,
            &text_element(document, "h2", "ph-join-heading", prompt)?,
        )?;
    }
    if let Some(note) = &act.note {
        append(
            &block,
            &text_element(document, "p", "ph-scene-note ph-scene-note-warn", note)?,
        )?;
    }
    let cards = element(document, "div", "ph-cards ph-join-cards")?;
    for item in &act.cards {
        append(&cards, &card(document, item)?)?;
    }
    append(&block, &cards)?;
    Ok(Some(block))
}

/// The seat's last roll in one line ("History 17 vs DC 10: success"), a tap that opens the full
/// card on Roll.
fn roll_summary_line(
    document: &Document,
    roll: &crate::fixture::RollView,
) -> Result<Element, JsValue> {
    let action = crate::phone_kit::nav::page_action(crate::pages::sheet::ROLL_PAGE);
    kit_button(
        document,
        "ph-roll-summary",
        &crate::pages::sheet::roll_summary(roll),
        Some(&action),
        false,
    )
}

/// Compact single-row called-check card on Act: caller portrait attribution, check title + DC +
/// mode metadata, and the shared chamfered brass Roll CTA so >= 3 choices remain above the fold.
fn roll_call(
    document: &Document,
    call: &crate::seat::wire::PendingRoll,
    caller_hint: Option<&str>,
) -> Result<Element, JsValue> {
    let card = kit_card(document, "div", "ph-roll-call", None)?;
    let caller = caller_hint.and_then(crate::app::pages::resolve_live_portrait);
    let (caller_name, caller_media, caller_crop, is_narrator) = match caller {
        Some((who, media, crop)) => (who, Some(media), crop, false),
        None => ("Storyteller".to_owned(), None, None, true),
    };
    append(
        &card,
        &crate::phone_kit::draw::talk::mini_avatar(
            document,
            caller_media.as_deref(),
            caller_crop,
            &caller_name,
            is_narrator,
        )?,
    )?;

    let copy = element(document, "div", "ph-roll-call-copy")?;
    append(
        &copy,
        &text_element(document, "h2", "ph-roll-call-title", &call.title)?,
    )?;
    let mut meta = Vec::new();
    meta.push(format!("Called by {caller_name}"));
    if let Some(target) = &call.target {
        meta.push(format!("{} {}", target.label.trim(), target.value));
    }
    if let Some(mode) = crate::kit::roll_card::mode_word(call.mode) {
        meta.push(mode.to_owned());
    }
    append(
        &copy,
        &text_element(document, "span", "ph-roll-call-meta", &meta.join(" · "))?,
    )?;
    append(&card, &copy)?;

    let action = SeatTap::Roll.action();
    let button = kit_button(
        document,
        "ph-btn ph-btn-primary ph-roll-call-button",
        "Roll",
        Some(&action),
        false,
    )?;
    append(&card, &button)?;
    Ok(card)
}

fn name_field(document: &Document, screen: &JoinScreen) -> Result<Element, JsValue> {
    let label = element(document, "label", "ph-join-field")?;
    append(
        &label,
        &text_element(
            document,
            "span",
            "ph-join-field-label",
            screen.field_label.as_deref().unwrap_or("Name"),
        )?,
    )?;
    let placeholder = screen.field_placeholder.as_deref().unwrap_or("Your name");
    let input = if screen.field_multiline {
        let area = element(document, "textarea", "ph-join-name")?;
        area.set_attribute("id", NAME_FIELD_ID)?;
        area.set_attribute("rows", "5")?;
        area.set_attribute("placeholder", placeholder)?;
        area
    } else {
        let field = element(document, "input", "ph-join-name")?;
        field.set_attribute("id", NAME_FIELD_ID)?;
        field.set_attribute("type", "text")?;
        if screen.field_label.is_none() {
            field.set_attribute("autocomplete", "nickname")?;
            field.set_attribute("enterkeyhint", "go")?;
        } else {
            field.set_attribute("autocomplete", "off")?;
        }
        field.set_attribute("placeholder", placeholder)?;
        field
    };
    append(&label, &input)?;
    Ok(label)
}

fn button(document: &Document, spec: &JoinButton) -> Result<Element, JsValue> {
    kit_shell::button(
        document,
        &ButtonSpec {
            label: spec.label.clone(),
            kind: spec.kind,
            enabled: true,
            reason: None,
            action: Some(spec.tap.action()),
        },
    )
}

/// The player's own hero, large: the picture fitted whole (the portrait with the loader while the
/// ready picture is made), name, species and class, and the ready state, lit when ready.
fn showcase(document: &Document, hero: &Showcase) -> Result<Element, JsValue> {
    let class = if hero.ready {
        "ph-glass ph-showcase ph-lit ph-showcase-ready"
    } else {
        "ph-glass ph-showcase"
    };
    let card = kit_card(document, "figure", class, None)?;
    let stage = kit_card(document, "div", "ph-showcase-stage", hero.action.as_deref())?;
    match photo(
        document,
        "ph-showcase-image",
        hero.picture.as_deref(),
        &hero.name,
    )? {
        Some(image) => append(&stage, &image)?,
        // Until a picture exists the hero shows as text: an initial, with the name and build in
        // the caption below.
        None if !hero.making && !hero.name.is_empty() => {
            let initial = hero
                .name
                .chars()
                .next()
                .map(|first| first.to_uppercase().collect::<String>())
                .unwrap_or_default();
            append(
                &stage,
                &text_element(document, "div", "ph-stage-initial", &initial)?,
            )?;
        }
        None => append(
            &stage,
            &icon(document, Icon::Silhouette, "ph-stage-silhouette")?,
        )?,
    }
    if hero.making {
        append(&stage, &kit_shell::loader(document)?)?;
    }
    append(&card, &stage)?;
    let caption = element(document, "figcaption", "ph-showcase-caption")?;
    append(
        &caption,
        &text_element(document, "h2", "ph-showcase-name", &hero.name)?,
    )?;
    append(
        &caption,
        &text_element(document, "p", "ph-showcase-build", &hero.build)?,
    )?;
    let pill = if hero.ready {
        Pill {
            text: "Ready".to_owned(),
            tone: PillTone::Good,
            glyph: None,
        }
    } else {
        Pill {
            text: "Not ready".to_owned(),
            tone: PillTone::Warn,
            glyph: None,
        }
    };
    append(&caption, &kit_shell::pill(document, &pill)?)?;
    if let Some(tap) = hero.inspect {
        let action = tap.action();
        let inspect = kit_button(
            document,
            "ph-inline-link",
            "View sheet ›",
            Some(&action),
            false,
        )?;
        inspect.set_attribute("aria-label", &format!("Inspect {}", hero.name))?;
        append(&caption, &inspect)?;
    }
    append(&card, &caption)?;
    Ok(card)
}

/// The other players at the table, small: picture, name and ready state; away players dimmed.
/// Seated players with a chosen hero render as accessible buttons that open their public profile.
fn table(document: &Document, cards: &[TableCard]) -> Result<Element, JsValue> {
    let row = element(document, "div", "ph-table-cards")?;
    for player in cards {
        let mut class = String::from("ph-glass ph-table-card");
        if player.ready {
            class.push_str(" ph-lit");
        }
        if player.away {
            class.push_str(" ph-table-away");
        }
        let card = if let Some(tap) = player.tap {
            let action = tap.action();
            let button = kit_icon_button(
                document,
                &class,
                &format!("Inspect {}", player.name),
                Some(&action),
                false,
                None,
            )?;
            set_style(
                &button,
                "border:0;color:inherit;cursor:pointer;width:100%;font:inherit;",
            )?;
            button
        } else {
            kit_card(document, "div", &class, None)?
        };
        match photo(
            document,
            "ph-table-image",
            player.picture.as_deref(),
            &player.name,
        )? {
            Some(image) => append(&card, &image)?,
            None => append(
                &card,
                &icon(document, Icon::Silhouette, "ph-table-silhouette")?,
            )?,
        }
        append(
            &card,
            &text_element(document, "span", "ph-table-name", &player.name)?,
        )?;
        let state = match (player.away, player.ready) {
            (true, _) => "Away",
            (false, true) => "Ready",
            (false, false) => "Not ready",
        };
        append(
            &card,
            &text_element(document, "span", "ph-table-state", state)?,
        )?;
        if let Some(hint) = &player.hint {
            append(
                &card,
                &text_element(document, "span", "ph-table-state", hint)?,
            )?;
        }
        append(&row, &card)?;
    }
    Ok(row)
}

fn body(document: &Document, screen: &JoinScreen) -> Result<Element, JsValue> {
    let body = element(document, "main", "ph-body ph-join-body")?;
    if let Some(top) = &screen.top_button {
        append(&body, &button(document, top)?)?;
    }
    if let Some(banner) = &screen.room {
        append(&body, &room(document, banner)?)?;
    }
    if let Some(hero) = &screen.showcase {
        append(&body, &showcase(document, hero)?)?;
    }
    if let Some(heading) = &screen.heading {
        append(
            &body,
            &text_element(document, "h2", "ph-join-heading", heading)?,
        )?;
    }
    if let Some(lead) = &screen.lead {
        append(&body, &text_element(document, "p", "ph-join-lead", lead)?)?;
    }
    if let Some(notice) = &screen.notice {
        append(&body, &kit_shell::status(document, notice)?)?;
    }
    for item in &screen.blocks {
        append(&body, &kit_page::block(document, item)?)?;
    }
    if !screen.cards.is_empty() {
        let cards = element(document, "div", "ph-cards ph-join-cards")?;
        for (index, item) in screen.cards.iter().enumerate() {
            if let Some(action) = screen.card_actions.get(index) {
                let row = element(document, "div", "ph-hero-row")?;
                append(&row, &card(document, item)?)?;
                let tap_action = action.tap.action();
                let manage = kit_button(
                    document,
                    "ph-glass ph-hero-manage",
                    &action.label,
                    Some(&tap_action),
                    false,
                )?;
                manage.set_attribute(
                    "aria-label",
                    &format!("{} {}", action.label, item.card.label),
                )?;
                append(&row, &manage)?;
                append(&cards, &row)?;
            } else {
                append(&cards, &card(document, item)?)?;
            }
        }
        append(&body, &cards)?;
    }
    if screen.name_field {
        append(&body, &name_field(document, screen)?)?;
    }
    if !screen.body_buttons.is_empty() {
        let actions = element(document, "div", "ph-join-body-actions")?;
        for spec in &screen.body_buttons {
            append(&actions, &button(document, spec)?)?;
        }
        append(&body, &actions)?;
    }
    if !screen.table.is_empty() {
        append(&body, &table(document, &screen.table)?)?;
    }
    if !screen.roster.is_empty() {
        let row = element(document, "div", "ph-pill-row")?;
        for player in &screen.roster {
            append(&row, &kit_shell::pill(document, player)?)?;
        }
        append(&body, &row)?;
    }
    if let Some(empty) = &screen.empty {
        append(&body, &kit_shell::empty(document, empty)?)?;
    }
    if let Some(loading) = &screen.loading {
        append(&body, &kit_shell::loading(document, loading)?)?;
    }
    Ok(body)
}

/// Whether a lobby button is a host-only management control tucked into the collapsible Host
/// controls drawer so the pinned bottom dock stays compact above the fold.
fn is_lobby_host_management(tap: SeatTap) -> bool {
    matches!(
        tap,
        SeatTap::Host(_) | SeatTap::RoomPrivacy(_) | SeatTap::HostKick(_)
    )
}

/// Whether a lobby button belongs in the 30% dock overflow menu (`Switch hero`, `Add credits`,
/// `Leave table`, and `Not ready` when a primary `Start the game` CTA occupies the 70% slot).
fn is_lobby_overflow(tap: SeatTap, has_start_primary: bool) -> bool {
    matches!(
        tap,
        SeatTap::SwitchHero | SeatTap::AskContributePool | SeatTap::AskLeave
    ) || (has_start_primary && matches!(tap, SeatTap::Act(crate::seat::wire::LobbyStep::Unready)))
}

/// Builds the 30% lobby overflow `<details>` menu (`Switch hero`, `Add credits`, and danger-red
/// `Leave table` which opens the confirmation modal).
fn lobby_overflow_menu(document: &Document, items: &[&JoinButton]) -> Result<Element, JsValue> {
    let details = element(document, "details", "ph-dock-overflow")?;
    let summary = text_element(document, "summary", "ph-dock-overflow-trigger", "Options")?;
    summary.set_attribute("aria-label", "More lobby options")?;
    append(&details, &summary)?;
    let menu = element(document, "div", "ph-dock-overflow-menu")?;
    menu.set_attribute("role", "menu")?;
    let (danger, normal): (Vec<&JoinButton>, Vec<&JoinButton>) = items
        .iter()
        .copied()
        .partition(|spec| matches!(spec.tap, SeatTap::AskLeave));
    for spec in &normal {
        let label = match spec.tap {
            SeatTap::AskContributePool => "Add credits",
            _ => spec.label.as_str(),
        };
        let action = spec.tap.action();
        let item = kit_button(document, "ph-dock-menu-item", label, Some(&action), false)?;
        item.set_attribute("role", "menuitem")?;
        append(&menu, &item)?;
    }
    if !normal.is_empty() && !danger.is_empty() {
        append(&menu, &element(document, "div", "ph-dock-menu-sep")?)?;
    }
    for spec in &danger {
        let action = spec.tap.action();
        let item = kit_button(
            document,
            "ph-dock-menu-item ph-dock-menu-danger",
            "Leave table",
            Some(&action),
            false,
        )?;
        item.set_attribute("role", "menuitem")?;
        append(&menu, &item)?;
    }
    append(&details, &menu)?;
    Ok(details)
}

/// One join screen, in the kit's regions (`phone_kit::draw::regions`).
pub fn build(document: &Document, screen: &JoinScreen) -> Result<Element, JsValue> {
    let body_el = body(document, screen)?;
    // Only tuck host management buttons into the collapsible Lobby drawer when actually on the
    // seated Lobby waiting screen — NEVER hide buttons on Host Menu / New Adventure / Story /
    // Review screens (`BL-18` #1).
    let in_seated_lobby = screen.showcase.is_some()
        || (!screen.table.is_empty()
            && screen.buttons.iter().any(|spec| {
                matches!(
                    spec.tap,
                    SeatTap::Act(_) | SeatTap::SwitchHero | SeatTap::AskLeave
                )
            }));
    let (host_buttons, rest_buttons): (Vec<&JoinButton>, Vec<&JoinButton>) = screen
        .buttons
        .iter()
        .partition(|spec| in_seated_lobby && is_lobby_host_management(spec.tap));
    let has_start_primary = rest_buttons
        .iter()
        .any(|spec| matches!(spec.tap, SeatTap::Act(crate::seat::wire::LobbyStep::Start)));
    let (overflow_buttons, dock_buttons): (Vec<&JoinButton>, Vec<&JoinButton>) =
        rest_buttons.into_iter().partition(|spec| {
            screen.showcase.is_some() && is_lobby_overflow(spec.tap, has_start_primary)
        });
    if !host_buttons.is_empty() {
        let drawer = element(document, "details", "ph-lobby-host-drawer")?;
        append(
            &drawer,
            &text_element(
                document,
                "summary",
                "ph-lobby-host-summary",
                "Host controls & manage seats",
            )?,
        )?;
        let grid = element(document, "div", "ph-lobby-host-grid")?;
        for spec in host_buttons {
            append(&grid, &button(document, spec)?)?;
        }
        append(&drawer, &grid)?;
        append(&body_el, &drawer)?;
    }
    let dock_class = if screen.showcase.is_some() && !overflow_buttons.is_empty() {
        "ph-dock ph-join-dock ph-dock-lobby-split"
    } else {
        "ph-dock ph-join-dock"
    };
    let dock = element(document, "div", dock_class)?;
    for spec in dock_buttons {
        append(&dock, &button(document, spec)?)?;
    }
    if !overflow_buttons.is_empty() {
        append(&dock, &lobby_overflow_menu(document, &overflow_buttons)?)?;
    }
    // When the hero showcase card is shown, it already displays the Ready / Not ready pill.
    let top_status = if screen.showcase.is_some() {
        None
    } else {
        screen.status.as_ref()
    };
    let drawn = regions(
        document,
        "ph-live ph-join",
        screen.link_down,
        screen.header.as_ref(),
        top_status,
        &body_el,
        &dock,
    )?;
    if let Some(open) = &screen.viewer {
        append(&drawn, &crate::view::look::viewer(document, open)?)?;
    }
    if let Some(confirm) = screen.confirm {
        append(
            &drawn,
            &kit_scrim(
                document,
                "ph-confirm-scrim",
                &SeatTap::CancelConfirm.action(),
            )?,
        )?;
        append(
            &drawn,
            &crate::phone_kit::draw::nav::confirm_sheet(
                document,
                confirm,
                screen.session_pool_micro_usd.unwrap_or(0),
                crate::pages::screens::SESSION_COMPUTE_CAP_MICRO_USD,
                &SeatTap::CancelConfirm.action(),
            )?,
        )?;
    }
    Ok(drawn)
}

/// The join board of the phone gallery (`?phone_kit=join`): every join screen side by side, each
/// in a phone frame with its name, or `None` when the address names another board. A development
/// tool only.
#[cfg(debug_assertions)]
pub fn gallery_page(document: &Document) -> Result<Option<Element>, JsValue> {
    use crate::phone_kit::draw::ensure_style;
    use crate::phone_kit::draw::gallery::figure;
    use crate::seat::samples::{join_samples, names_join_board};
    use crate::seat::screen::screen_of;

    let window = web_sys::window().ok_or_else(|| JsValue::from_str("the page has no window"))?;
    if !names_join_board(&window.location().search()?) {
        return Ok(None);
    }
    ensure_style(document)?;
    let page = element(document, "div", "ph-gallery")?;
    append(
        &page,
        &text_element(
            document,
            "h1",
            "ph-gallery-tag",
            "Phone kit board: joining, from the room to a seat",
        )?,
    )?;
    let figures = element(document, "div", "ph-figures")?;
    for (title, machine) in join_samples() {
        let drawn = screen_of(&machine)
            .map(|screen| build(document, &screen))
            .transpose()?;
        append(&figures, &figure(document, title, drawn.as_ref())?)?;
    }
    append(&page, &figures)?;
    Ok(Some(page))
}
