//! The turn-order tracker on the page (`turn_order` lays it out): a ladder on the right edge, the
//! active combatant on top, large and lit, each row a portrait from the figures' art, the name,
//! the initiative and the marks (next, reaction used, down, dead). Rows keep their element from
//! read to read and glide to their new place; the one whose turn ended drops out of the top and
//! fades back in at its new place. A turn change also sweeps a streak of its side's colour
//! behind the banner, which names the new turn. Between the name and the initiative each row
//! shows its states as small glyphs (`turn_order::GlyphTable`), each popping in and fading out
//! as it comes and goes. Text is set as text, never as markup; the look is in
//! `static/index.html`.
use std::collections::BTreeMap;

use wasm_bindgen::JsCast;
use web_sys::{Document, HtmlElement};

use crate::hud::{element, text_child};
use crate::hud_format::ladder_row_note;
use crate::sprites::SpriteManifest;
use crate::turn_order::{
    GlyphChange, GlyphPicture, GlyphTable, LadderRow, RowGlyphs, RowMark, ShownGlyph, ladder,
    shared_name,
};
use crate::wire::{BattleView, CreatureSize, vfx_file_address};

/// Paints the art of combatant `id` of `kind` and `size` into `portrait` (preferring an explicit
/// tabletop `portrait_url` when present, otherwise falling back to the sprite manifest's `--art`,
/// marked `data-silhouette` and the kind's initial as `data-mark` when standing in for missing
/// art); false when neither supplies art.
pub(crate) fn paint_portrait(
    portrait: &HtmlElement,
    sprites: Option<&SpriteManifest>,
    id: &str,
    kind: &str,
    size: CreatureSize,
    portrait_url: Option<&str>,
) -> bool {
    if let Some(url) = portrait_url.filter(|url| url.starts_with('/')) {
        let address = crate::fetch::scoped(url);
        let _ = portrait
            .style()
            .set_property("--art", &format!("url(\"{address}\")"));
        let _ = portrait.toggle_attribute_with_force("data-silhouette", false);
        let _ = portrait.toggle_attribute_with_force("data-custom-portrait", true);
        let _ = portrait.remove_attribute("data-mark");
        return true;
    }
    let _ = portrait.toggle_attribute_with_force("data-custom-portrait", false);
    let Some(art) = sprites.and_then(|sprites| sprites.art.get(sprites.art_for(id, kind, size)?))
    else {
        let initial: String = kind.chars().take(1).flat_map(char::to_uppercase).collect();
        let _ = portrait.toggle_attribute_with_force("data-silhouette", true);
        let _ = portrait.set_attribute("data-mark", &initial);
        return false;
    };
    let address = crate::fetch::scoped(&vfx_file_address(&art.file));
    let _ = portrait
        .style()
        .set_property("--art", &format!("url(\"{address}\")"));
    let _ = portrait.toggle_attribute_with_force("data-silhouette", art.silhouette);
    if art.silhouette {
        let initial: String = kind.chars().take(1).flat_map(char::to_uppercase).collect();
        let _ = portrait.set_attribute("data-mark", &initial);
    } else {
        let _ = portrait.remove_attribute("data-mark");
    }
    true
}

/// Restarts `class` on `element`: the class comes back after a layout read, which restarts its
/// animation.
pub(crate) fn restart_class(element: &HtmlElement, base: &str, class: &str) {
    element.set_class_name(base);
    let _ = element.offset_width();
    element.set_class_name(&format!("{base} {class}"));
}

/// One row's element and what it showed last.
struct RowElement {
    root: HtmlElement,
    portrait: HtmlElement,
    name: HtmlElement,
    note: HtmlElement,
    initiative: HtmlElement,
    mark: RowMark,
    /// The glyphs' strip, the glyphs in it by state id (the "+N" by [`MORE_KEY`]), those fading
    /// out (gone at the next read) and the states it showed last, most severe first.
    glyph_strip: HtmlElement,
    glyphs: Vec<(String, HtmlElement)>,
    leaving: Vec<HtmlElement>,
    states: Vec<String>,
}

/// The key of a row's "+N" among its glyphs.
const MORE_KEY: &str = "+";
/// The namespace of the glyphs' SVG.
const SVG: &str = "http://www.w3.org/2000/svg";

/// The ladder and the turn sweep.
pub struct TurnOrderPanel {
    document: Document,
    root: HtmlElement,
    list: HtmlElement,
    divider: HtmlElement,
    sweep: HtmlElement,
    /// A row per first combatant id.
    rows: BTreeMap<String, RowElement>,
    sprites: Option<SpriteManifest>,
    /// The active combatant and round last shown, for the sweep.
    shown_turn: Option<(u32, String)>,
    glyph_table: GlyphTable,
}

impl TurnOrderPanel {
    pub fn new(document: &Document) -> Option<Self> {
        let root = element(document, "div", "ladder")?;
        let heading = element(document, "div", "ladder-heading")?;
        text_child(document, &heading, "span", "ladder-title", "Turn order")?;
        root.append_child(&heading).ok()?;
        let list = element(document, "div", "ladder-list")?;
        let divider = text_child(document, &list, "div", "ladder-divider", "")?;
        root.append_child(&list).ok()?;
        let sweep = element(document, "div", "turn-sweep")?;
        // The built-in manifest parses (`turn_order_tests`).
        let glyph_table = GlyphTable::built_in().ok()?;
        document.body()?.append_child(&root).ok()?;
        document.body()?.append_child(&sweep).ok()?;
        Some(Self {
            document: document.clone(),
            root,
            list,
            divider,
            sweep,
            rows: BTreeMap::new(),
            sprites: None,
            shown_turn: None,
            glyph_table,
        })
    }

    /// The figures' art, for the portraits.
    pub fn set_art(&mut self, sprites: SpriteManifest) {
        self.sprites = Some(sprites);
        self.rows.values().for_each(|row| row.root.remove());
        self.rows.clear();
    }

    /// Hides the ladder (the opening plays), or shows it assembling row by row.
    pub fn set_assembling(&self, hidden: bool) {
        let class = if hidden {
            "ladder hidden"
        } else {
            "ladder assembling"
        };
        self.root.set_class_name(class);
    }

    /// The screen point of combatant `id`'s row (its portrait's centre), in CSS pixels.
    pub fn slot_point(&self, id: &str) -> Option<[f64; 2]> {
        let row = self.rows.values().find(|row| {
            row.root
                .get_attribute("data-ids")
                .is_some_and(|ids| ids.split(',').any(|one| one == id))
        })?;
        Some(page_centre(&row.portrait))
    }

    /// Shows `battle`'s turn order; a new turn sweeps a streak behind the banner unless `quiet`
    /// (the opening announces the first turn itself). Returns the rows whose glyphs changed, for
    /// the logs (`turn_order::glyph_log`).
    pub fn show(&mut self, battle: &BattleView, quiet: bool) -> Vec<GlyphChange> {
        let running = battle.phase == "running" && battle.winner.is_none();
        let _ = self
            .root
            .toggle_attribute_with_force("data-off", !running || battle.initiative.is_empty());
        let (rows, divider) = ladder(battle);
        let keys: Vec<String> = rows.iter().map(|row| row.ids[0].clone()).collect();
        self.rows.retain(|key, row| {
            let kept = keys.contains(key);
            if !kept {
                row.root.remove();
            }
            kept
        });
        let mut changes = Vec::new();
        let document = self.document.clone();
        let view_box = self.glyph_table.view_box;
        for (index, row) in rows.iter().enumerate() {
            let glyphs = self.glyph_table.row(&row.states);
            let Some(element) = self.row(&row.ids[0]) else {
                continue;
            };
            fill_row(element, row, index, battle);
            if let Some(change) = show_glyphs(&document, element, &row.ids[0], &glyphs, view_box) {
                changes.push(change);
            }
        }
        match divider {
            Some(divider) => {
                self.divider
                    .set_text_content(Some(&format!("Round {}", divider.round)));
                let _ = self
                    .divider
                    .style()
                    .set_property("top", &format!("{:.2}vh", divider.top_vh));
                let _ = self.divider.remove_attribute("hidden");
            }
            None => {
                let _ = self.divider.set_attribute("hidden", "");
            }
        }
        self.paint_portraits(battle);
        self.sweep_turn(battle, quiet);
        changes
    }

    /// Sweeps a streak of the new active combatant's side behind the banner when the turn changed.
    fn sweep_turn(&mut self, battle: &BattleView, quiet: bool) {
        let turn = battle
            .active
            .as_ref()
            .filter(|_| battle.phase == "running")
            .map(|active| (battle.round, active.clone()));
        if turn == self.shown_turn {
            return;
        }
        let first_seen = self.shown_turn.is_none();
        self.shown_turn = turn.clone();
        let Some((_, active)) = turn else {
            return;
        };
        if quiet || first_seen {
            return;
        }
        let Some(combatant) = battle.combatants.iter().find(|one| one.id == active) else {
            return;
        };
        restart_class(
            &self.sweep,
            &format!("turn-sweep {}", combatant.side.key()),
            "go",
        );
    }

    /// The row element of first combatant `key`, made when it has none yet.
    fn row(&mut self, key: &str) -> Option<&mut RowElement> {
        if !self.rows.contains_key(key) {
            let document = &self.document;
            let root = element(document, "div", "ladder-row")?;
            let portrait = element(document, "div", "ladder-portrait")?;
            root.append_child(&portrait).ok()?;
            let text = element(document, "div", "ladder-text")?;
            let name = text_child(document, &text, "div", "ladder-name", "")?;
            let note = text_child(document, &text, "div", "ladder-note", "")?;
            root.append_child(&text).ok()?;
            let glyph_strip = element(document, "div", "ladder-glyphs")?;
            root.append_child(&glyph_strip).ok()?;
            let initiative = text_child(document, &root, "div", "ladder-initiative", "")?;
            self.list.append_child(&root).ok()?;
            self.rows.insert(
                key.to_owned(),
                RowElement {
                    root,
                    portrait,
                    name,
                    note,
                    initiative,
                    mark: RowMark::Later,
                    glyph_strip,
                    glyphs: Vec::new(),
                    leaving: Vec::new(),
                    states: Vec::new(),
                },
            );
        }
        self.rows.get_mut(key)
    }

    /// Sets each row's portrait from the custom visual or manifest art, updating if the source
    /// changes.
    fn paint_portraits(&self, battle: &BattleView) {
        for (key, row) in &self.rows {
            let Some(combatant) = battle.combatants.iter().find(|one| &one.id == key) else {
                continue;
            };
            let portrait_url = combatant
                .visual
                .as_ref()
                .and_then(|visual| visual.portrait_url.as_deref());
            let desired_key = portrait_url.unwrap_or("manifest");
            if row.portrait.get_attribute("data-art").as_deref() == Some(desired_key) {
                continue;
            }
            if paint_portrait(
                &row.portrait,
                self.sprites.as_ref(),
                &combatant.id,
                &combatant.kind,
                combatant.size,
                portrait_url,
            ) {
                let _ = row.portrait.set_attribute("data-art", desired_key);
            }
        }
    }
}

/// Shows `row` (the `index`th of the ladder) in `element`.
fn fill_row(element: &mut RowElement, row: &LadderRow, index: usize, battle: &BattleView) {
    let mark = match row.mark {
        RowMark::Active => "active",
        RowMark::Next => "next",
        RowMark::Later => "later",
    };
    let mut class = format!("ladder-row {} {mark}", row.side.key());
    if row.dead {
        class.push_str(" dead");
    } else if row.down {
        class.push_str(" down");
    }
    if row.reaction_used {
        class.push_str(" reacted");
    }
    // The combatant whose turn just ended leaves the top and fades in at its new place rather
    // than sliding through the whole ladder.
    let rejoins = element.mark == RowMark::Active && row.mark != RowMark::Active;
    if rejoins {
        class.push_str(" rejoin");
        element.root.set_class_name("ladder-row");
        let _ = element.root.offset_width();
    }
    element.root.set_class_name(&class);
    element.mark = row.mark;
    let style = element.root.style();
    let _ = style.set_property("top", &format!("{:.2}vh", row.top_vh));
    let _ = style.set_property("height", &format!("{:.2}vh", row.height_vh));
    let _ = style.set_property("--row-index", &index.to_string());
    let _ = element.root.set_attribute("data-ids", &row.ids.join(","));
    let name = if row.ids.len() > 1 {
        format!("{} \u{00d7}{}", shared_name(&row.name), row.ids.len())
    } else {
        row.name.clone()
    };
    element.name.set_text_content(Some(&name));
    let waiting = battle
        .waiting_on
        .as_ref()
        .is_some_and(|id| row.ids.contains(id));
    let note = ladder_row_note(row.mark, row.down, row.dead, waiting);
    element.note.set_text_content(Some(note));
    if waiting {
        add_class(&element.root, "waiting");
    }
    element.initiative.set_text_content(Some(
        &row.initiative
            .map_or_else(String::new, |total| total.to_string()),
    ));
}

/// Shows `glyphs` in `row`'s strip: a glyph kept stays put, a new one pops in, one gone fades
/// out where it stood; returns the change for the logs when the states shown changed (`actor` is
/// the row's first combatant).
fn show_glyphs(
    document: &Document,
    row: &mut RowElement,
    actor: &str,
    glyphs: &RowGlyphs,
    view_box: u32,
) -> Option<GlyphChange> {
    let states: Vec<String> = glyphs
        .shown
        .iter()
        .map(|glyph| glyph.id.clone())
        .chain(glyphs.more.iter().cloned())
        .collect();
    for gone in row.leaving.drain(..) {
        gone.remove();
    }
    let mut keys: Vec<&str> = glyphs.shown.iter().map(|glyph| glyph.id.as_str()).collect();
    if !glyphs.more.is_empty() {
        keys.push(MORE_KEY);
    }
    let shown: Vec<&str> = row.glyphs.iter().map(|(key, _)| key.as_str()).collect();
    if shown != keys {
        let (kept, gone): (Vec<_>, Vec<_>) = row
            .glyphs
            .drain(..)
            .partition(|(key, _)| keys.contains(&key.as_str()));
        for (_, glyph) in gone {
            // It fades out where it stood, clear of the glyphs that close up.
            let _ = glyph
                .style()
                .set_property("left", &format!("{}px", glyph.offset_left()));
            add_class(&glyph, "leaving");
            row.leaving.push(glyph);
        }
        for glyph in &glyphs.shown {
            let made = match kept.iter().find(|(key, _)| key == &glyph.id) {
                Some((_, kept)) => {
                    // Moved, not remade: no class that would replay its arrival.
                    kept.set_class_name(&format!("ladder-glyph {}", glyph.kind.key()));
                    Some(kept.clone())
                }
                None => glyph_element(document, glyph, view_box),
            };
            // A refused element leaves the row a glyph short.
            if let Some(made) = made {
                let _ = row.glyph_strip.append_child(&made);
                row.glyphs.push((glyph.id.clone(), made));
            }
        }
        if !glyphs.more.is_empty() {
            let more = match kept.iter().find(|(key, _)| key == MORE_KEY) {
                Some((_, kept)) => {
                    kept.set_class_name("ladder-glyph more");
                    Some(kept.clone())
                }
                None => element(document, "span", "ladder-glyph more entering"),
            };
            if let Some(more) = more {
                let _ = row.glyph_strip.append_child(&more);
                row.glyphs.push((MORE_KEY.to_owned(), more));
            }
        }
    }
    if let Some((_, more)) = row.glyphs.iter().find(|(key, _)| key == MORE_KEY) {
        let label = format!("{} more: {}", glyphs.more.len(), glyphs.more.join(", "));
        more.set_text_content(Some(&format!("+{}", glyphs.more.len())));
        let _ = more.set_attribute("title", &label);
        let _ = more.set_attribute("aria-label", &label);
    }
    if states == row.states {
        return None;
    }
    row.states.clone_from(&states);
    Some(GlyphChange {
        actor: actor.to_owned(),
        states,
    })
}

/// A new glyph badge for `glyph`, popping in: its path in a `view_box` square, or its initial
/// by a dot; named by its label.
fn glyph_element(document: &Document, glyph: &ShownGlyph, view_box: u32) -> Option<HtmlElement> {
    let badge = element(
        document,
        "span",
        &format!("ladder-glyph {} entering", glyph.kind.key()),
    )?;
    let _ = badge.set_attribute("role", "img");
    let _ = badge.set_attribute("aria-label", &glyph.label);
    let _ = badge.set_attribute("title", &glyph.label);
    let _ = badge.set_attribute("data-state", &glyph.id);
    match &glyph.picture {
        GlyphPicture::Path(data) => {
            let svg = document.create_element_ns(Some(SVG), "svg").ok()?;
            let _ = svg.set_attribute("viewBox", &format!("0 0 {view_box} {view_box}"));
            let _ = svg.set_attribute("aria-hidden", "true");
            let path = document.create_element_ns(Some(SVG), "path").ok()?;
            let _ = path.set_attribute("d", data);
            svg.append_child(&path).ok()?;
            badge.append_child(&svg).ok()?;
        }
        GlyphPicture::Initial(initial) => {
            add_class(&badge, "initial");
            badge.set_text_content(Some(&initial.to_string()));
        }
    }
    Some(badge)
}

/// Adds `class` to `element`'s classes.
pub(crate) fn add_class(element: &HtmlElement, class: &str) {
    element.set_class_name(&format!("{} {class}", element.class_name()));
}

/// The centre of `element` on the page, in CSS pixels, from its layout offsets (transforms not
/// counted).
pub(crate) fn page_centre(element: &HtmlElement) -> [f64; 2] {
    let (mut left, mut top) = (0.0, 0.0);
    let mut at: Option<HtmlElement> = Some(element.clone());
    while let Some(here) = at {
        left += f64::from(here.offset_left());
        top += f64::from(here.offset_top());
        at = here
            .offset_parent()
            .and_then(|parent| parent.dyn_into().ok());
    }
    [
        left + f64::from(element.offset_width()) / 2.0,
        top + f64::from(element.offset_height()) / 2.0,
    ]
}
