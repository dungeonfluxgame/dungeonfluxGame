//! The page's text: the turn banner (top centre: the round, whose turn it is, the outcome), the
//! level panel (level, load and script problems in red, data warnings, the splat, grid and battle
//! lines, the level picker and the keys), the battle feed panel, a name plate over each token
//! (name, class, hit points and a bar, conditions, death saves), and a full-page message when the
//! battlefield cannot be shown. Text is set as text, never as markup; the look is in
//! `static/battle-theme.css` and `static/index.html`.
use std::collections::{BTreeMap, BTreeSet};

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{Document, Element, HtmlElement, HtmlOptionElement, HtmlSelectElement};

use crate::camera::CameraFrame;
use crate::wire::{BattleView, CombatantView, LevelEntry, NarrationView, Side};

/// A plate's natural place: its bottom this far above its token's point, in CSS pixels (the
/// plate's pointer fills the gap; `--plate-gap` in `static/index.html`).
const PLATE_GAP_PX: f32 = 8.0;
/// The size of the spot kept clear around each token's point, in CSS pixels, so no plate hides
/// another token's point or the end of its leader.
const PLATE_POINT_PX: f32 = 10.0;
/// The space kept between two plates, and between a plate and the page's top, in CSS pixels.
const PLATE_PAD_PX: f32 = 3.0;
/// How many steps of half a plate's height a plate may rise to find room (two plates' height,
/// so a tight group's plates never stack up into the banner); a downed token's plate rises less
/// and never moves aside. A plate with no room within them hides, but the acting one's.
const PLATE_MAX_LIFTS: u8 = 4;
const PLATE_MAX_LIFTS_DOWN: u8 = 2;
/// A sideways move costs this much more than the same rise.
const PLATE_SIDE_COST: f32 = 1.4;
/// A plate keeps last frame's place while that place is free, unless a free place cheaper by more
/// than this, in CSS pixels, stayed free for [`PLATE_SETTLE_FRAMES`] frames in a row: plates
/// give way at once but come back only once the way back is clearly open.
const PLATE_KEEP_PX: f32 = 40.0;
const PLATE_SETTLE_FRAMES: u16 = 20;
/// A new place must be free by this much more than [`PLATE_PAD_PX`], in CSS pixels, so a plate
/// that moves does not have to move again on the next frame.
const PLATE_ROOM_PX: f32 = 10.0;
/// The page's panels (and the dice tray while it is up), which plates keep clear of, and how
/// often their places are read again, in frames.
const PANELS: &str = ".banner, .hud, .feed, .perf, .controls, .ladder, .dice-stage.shown";
const PANELS_READ_EVERY: u32 = 15;
/// Plates are laid out nearest the bottom of the screen first; a token's screen height counts
/// for that order only once it moved this far, in CSS pixels, so the order does not flick.
const PLATE_ORDER_PX: f32 = 24.0;
/// The page's keys and what each does, as the key list shows them. The roof cutaway's row is
/// first: its text carries whether the cutaway is on.
const KEYS: [(&str, &str); 21] = [
    ("C", "Roof cutaway"),
    ("G", "Walls and climbs"),
    ("I", "Inspect a square"),
    ("T", "Tilt-shift"),
    ("K", "Colour grade"),
    ("M", "Motion blur"),
    ("V", "Follow the action"),
    ("Home", "Whole battle"),
    ("Tab", "Next combatant"),
    ("1-9", "Combatant by initiative"),
    ("F", "Performance"),
    ("Alt+1 3 0", "Lock 24, 30 or no fps"),
    ("P", "Pause"),
    ("N", "Next turn"),
    ("R", "Restart"),
    ("` F2", "Tool panels on the TV"),
    ("E", "Effect gallery (with the tool panels)"),
    ("X", "View cutaway (with the tool panels)"),
    ("Drag", "Orbit (Shift keeps the follow)"),
    ("Right-drag", "Pan"),
    ("Wheel", "Zoom"),
];
/// A bar at or under this share of its hit points reads as wounded, and at or under the second
/// as critical.
const WOUNDED_SHARE: f64 = 0.5;
const CRITICAL_SHARE: f64 = 0.25;

/// A new `tag` element with `class`, not yet on the page.
pub(crate) fn element(document: &Document, tag: &str, class: &str) -> Option<HtmlElement> {
    let created = document.create_element(tag).ok()?;
    created.set_class_name(class);
    created.dyn_into().ok()
}

/// A `tag` element with `class` and `text`, added to `parent`.
pub(crate) fn text_child(
    document: &Document,
    parent: &Element,
    tag: &str,
    class: &str,
    text: &str,
) -> Option<HtmlElement> {
    let child = element(document, tag, class)?;
    child.set_text_content(Some(text));
    parent.append_child(&child).ok()?;
    Some(child)
}

/// Adds a row to the key list `list`: `key` as key caps (one per space-separated part) and what
/// it does. Answers the row's
/// description, for a row whose text changes.
pub(crate) fn key_row(
    document: &Document,
    list: &Element,
    key: &str,
    does: &str,
) -> Option<HtmlElement> {
    let row = element(document, "div", "key-row")?;
    let caps = element(document, "span", "key-caps")?;
    for cap in key.split(' ') {
        text_child(document, &caps, "kbd", "bt-key", cap)?;
    }
    row.append_child(&caps).ok()?;
    let description = text_child(document, &row, "span", "key-does", does)?;
    list.append_child(&row).ok()?;
    Some(description)
}

/// The share of `maximum` that `hit_points` is (0 to 1) and its bar's class: `healthy`,
/// `wounded` or `critical`.
pub(crate) fn health_of(hit_points: i64, maximum: i64) -> (f64, &'static str) {
    let share = if maximum > 0 {
        (hit_points.max(0) as f64 / maximum as f64).min(1.0)
    } else {
        0.0
    };
    let health = if share <= CRITICAL_SHARE {
        "critical"
    } else if share <= WOUNDED_SHARE {
        "wounded"
    } else {
        "healthy"
    };
    (share, health)
}

/// A rules key (`bardic_inspiration`, `enemies_defeated`) as words.
pub(crate) fn words(key: &str) -> String {
    key.replace('_', " ")
}

/// `text` with its first letter upper case.
fn capitalised(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// Shows `text` over the whole page (no WebGPU, a failed load).
pub fn show_message(document: &Document, text: &str) {
    let Some(message) = element(document, "div", "message") else {
        return;
    };
    let Some(card) = element(document, "div", "message-card bt-panel bt-panel-lit") else {
        return;
    };
    // A refused node leaves the message without its card.
    let _ = message.append_child(&card);
    let _ = text_child(
        document,
        &card,
        "div",
        "message-title",
        "DungeonFlux battlefield",
    );
    let _ = text_child(document, &card, "p", "message-text", text);
    if let Some(body) = document.body() {
        // Nothing more can be shown when the body refuses the node.
        let _ = body.append_child(&message);
    }
}

/// The turn banner: the round, the main line (whose turn, or who won) and a note under it.
struct Banner {
    root: HtmlElement,
    wave: HtmlElement,
    round: HtmlElement,
    main: HtmlElement,
    note: HtmlElement,
}

impl Banner {
    fn new(document: &Document) -> Option<Self> {
        let root = element(document, "div", "banner")?;
        let wave = text_child(document, &root, "div", "banner-wave", "")?;
        let round = text_child(document, &root, "div", "banner-round", "")?;
        let main = text_child(document, &root, "div", "banner-main", "")?;
        let rule = element(document, "div", "banner-rule")?;
        text_child(document, &rule, "span", "banner-diamond", "")?;
        root.append_child(&rule).ok()?;
        let note = text_child(document, &root, "div", "banner-note", "")?;
        document.body()?.append_child(&root).ok()?;
        Some(Self {
            root,
            wave,
            round,
            main,
            note,
        })
    }

    fn show(&self, battle: &BattleView, active: Option<&CombatantView>) {
        let (main, mut note, tone) = match (&battle.winner, battle.phase.as_str()) {
            (Some(winner), _) => {
                let mut victory_note = battle
                    .reason
                    .as_deref()
                    .map_or_else(String::new, |reason| capitalised(&words(reason)));
                if winner == "heroes"
                    && let Some(gauntlet) = &battle.gauntlet
                {
                    if gauntlet.wave_number < gauntlet.total_waves {
                        victory_note = format!(
                            "Wave {} cleared · Ready for Wave {}",
                            gauntlet.wave_number,
                            gauntlet.wave_number + 1
                        );
                    } else {
                        victory_note = "Gauntlet conquered!".to_owned();
                    }
                }
                (format!("{} win", capitalised(winner)), victory_note, "over")
            }
            (None, "ended") => ("The battle is over".to_owned(), String::new(), "over"),
            (None, "running") => match active {
                Some(combatant) => (
                    format!("{}'s turn", combatant.name),
                    String::new(),
                    combatant.side.key(),
                ),
                None => ("Between turns".to_owned(), String::new(), "neutral"),
            },
            _ => (
                "The battle is starting".to_owned(),
                String::new(),
                "neutral",
            ),
        };
        if battle.paused && battle.winner.is_none() {
            note = "Paused".to_owned();
        }
        self.root.set_class_name(&format!("banner {tone}"));
        let wave_text = match &battle.gauntlet {
            Some(gauntlet) => format!(
                "Wave {} of {} · {}",
                gauntlet.wave_number, gauntlet.total_waves, gauntlet.boss_name
            ),
            None => String::new(),
        };
        self.wave.set_text_content(Some(&wave_text));
        self.round.set_text_content(Some(&if battle.round > 0 {
            format!("Round {}", battle.round)
        } else {
            String::new()
        }));
        if self.main.text_content().as_deref() != Some(main.as_str()) {
            self.main.set_text_content(Some(&main));
            // A new main line rises in once: the class comes back after a layout read, which
            // restarts its animation.
            self.main.set_class_name("banner-main");
            let _ = self.main.offset_width();
            self.main.set_class_name("banner-main rise");
        }
        self.note.set_text_content(Some(&note));
    }
}

/// The panels and the token labels.
pub struct Hud {
    document: Document,
    banner: Banner,
    creator: HtmlElement,
    /// A load problem (no fight, no effects), shown under the level's name.
    alert: HtmlElement,
    stats: HtmlElement,
    turn: HtmlElement,
    status: HtmlElement,
    problems: HtmlElement,
    /// The roof cutaway's row in the key list.
    cutaway: HtmlElement,
    /// The inspect mode's square, empty while it is off.
    inspect: HtmlElement,
    feed: HtmlElement,
    /// The warning that data files failed to load, empty while none does.
    badge: HtmlElement,
    /// A name plate per combatant id.
    labels: BTreeMap<String, Plate>,
    /// The DM's spoken line, captioned under the banner, and the number of the line it shows.
    caption: HtmlElement,
    caption_number: u64,
    /// The panels' places on the page (left, top, width, height in CSS pixels) and the frames
    /// since they were read.
    panels: Vec<[f32; 4]>,
    panels_age: u32,
    /// The level picker's change listener, kept for as long as the picker is on the page.
    _picker_listener: Closure<dyn FnMut()>,
}

impl Hud {
    /// Builds the panel for `levels` with `current` picked; picking another level reloads the page
    /// with `?level=<id>`.
    pub fn new(document: &Document, levels: &[LevelEntry], current: &LevelEntry) -> Option<Self> {
        let banner = Banner::new(document)?;
        let panel = element(document, "div", "hud bt-panel")?;
        let heading = element(document, "div", "hud-heading")?;
        text_child(document, &heading, "div", "hud-title", &current.name)?;
        let creator = text_child(
            document,
            &heading,
            "div",
            "hud-creator",
            &format!("by {}", current.creator),
        )?;
        let alert = element(document, "div", "hud-alert")?;
        let badge = element(document, "div", "badge")?;
        let problems = element(document, "div", "hud-problems")?;
        let inspect = element(document, "div", "hud-inspect")?;
        let meta = element(document, "div", "hud-meta")?;
        let stats = text_child(document, &meta, "div", "hud-line", "")?;
        let turn = text_child(document, &meta, "div", "hud-line", "")?;
        let status = text_child(document, &meta, "div", "hud-line", "")?;
        let feed = element(document, "div", "feed bt-panel")?;
        let caption = element(document, "div", "narration-caption")?;
        let picker: HtmlSelectElement = element(document, "select", "bt-select hud-picker")?
            .dyn_into()
            .ok()?;
        picker.set_title("Level");
        for level in levels {
            let option: HtmlOptionElement =
                document.create_element("option").ok()?.dyn_into().ok()?;
            option.set_value(&level.id);
            option.set_text(&format!("{} ({})", level.name, level.creator));
            option.set_selected(level.id == current.id);
            picker.append_child(&option).ok()?;
        }
        let chosen = picker.clone();
        let listener = Closure::<dyn FnMut()>::new(move || {
            if let Some(window) = web_sys::window() {
                // A refused navigation leaves the current level showing.
                let _ = window
                    .location()
                    .set_search(&format!("level={}", chosen.value()));
            }
        });
        picker
            .add_event_listener_with_callback("change", listener.as_ref().unchecked_ref())
            .ok()?;
        let keys = document.create_element("details").ok()?;
        keys.set_class_name("hud-section");
        text_child(document, &keys, "summary", "", "Keys")?;
        let list = element(document, "div", "key-list")?;
        keys.append_child(&list).ok()?;
        let mut cutaway = None;
        for (key, does) in KEYS {
            let row = key_row(document, &list, key, does)?;
            cutaway.get_or_insert(row);
        }
        for part in [&heading, &alert, &badge, &problems, &inspect, &meta] {
            panel.append_child(part).ok()?;
        }
        panel.append_child(&picker).ok()?;
        panel.append_child(&keys).ok()?;
        document.body()?.append_child(&panel).ok()?;
        document.body()?.append_child(&feed).ok()?;
        document.body()?.append_child(&caption).ok()?;
        Some(Self {
            document: document.clone(),
            banner,
            creator,
            alert,
            stats,
            turn,
            status,
            problems,
            cutaway: cutaway?,
            inspect,
            feed,
            badge,
            labels: BTreeMap::new(),
            caption,
            caption_number: 0,
            panels: Vec::new(),
            panels_age: PANELS_READ_EVERY,
            _picker_listener: listener,
        })
    }

    /// The splats on the GPU out of the level's total, and the frame rate.
    pub fn set_stats(&self, resident: u32, total: u64, frames_per_second: f32) {
        self.stats.set_text_content(Some(&format!(
            "{resident} of {total} splats, {frames_per_second:.0} fps"
        )));
    }

    /// Shows whether the roof cutaway is on, in the key list.
    pub fn set_cutaway(&self, on: bool) {
        let state = if on { "on" } else { "off" };
        self.cutaway
            .set_text_content(Some(&format!("Roof cutaway: {state}")));
    }

    /// Shows the inspect mode's `text` (nothing while it is off).
    pub fn set_inspect(&self, text: Option<&str>) {
        self.inspect.set_text_content(text);
    }

    /// Shows a load problem under the level's name.
    pub fn set_problem(&self, text: &str) {
        self.alert.set_text_content(Some(text));
        self.creator.set_text_content(None);
    }

    /// Shows `battle`: a label per combatant (made, updated or removed), the banner, the turn and
    /// state lines, the errors and the feed.
    pub fn set_battle(&mut self, battle: &BattleView) {
        self.labels.retain(|id, plate| {
            let kept = battle
                .combatants
                .iter()
                .any(|combatant| &combatant.id == id);
            if !kept {
                plate.element.remove();
            }
            kept
        });
        for combatant in &battle.combatants {
            let active = battle.active.as_ref() == Some(&combatant.id);
            let document = self.document.clone();
            let Some(plate) = self.label(&combatant.id) else {
                continue;
            };
            fill_label(&document, &plate.element, combatant, active);
            plate.size = None;
            plate.rank = if active {
                PlateRank::Active
            } else if combatant.hit_points <= 0 {
                PlateRank::Down
            } else {
                PlateRank::Standing
            };
        }
        let active = battle.active.as_ref().and_then(|id| {
            battle
                .combatants
                .iter()
                .find(|combatant| &combatant.id == id)
        });
        self.banner.show(battle, active);
        let grid = &battle.grid;
        self.turn.set_text_content(Some(&format!(
            "Grid {} by {} from {}",
            grid.cols,
            grid.rows,
            words(grid.source.key())
        )));
        let pace = if battle.paused {
            "paused".to_owned()
        } else {
            format!("a tick every {:.1} s", f64::from(battle.tick_ms) / 1000.0)
        };
        let reloads = match battle.reload.count {
            1 => "scripts reloaded once".to_owned(),
            count => format!("scripts reloaded {count} times"),
        };
        self.status
            .set_text_content(Some(&format!("Battle {}, {pace}, {reloads}", battle.phase)));
        let mut problems: Vec<String> = Vec::new();
        if let Some(error) = &battle.script_error {
            problems.push(format!("Script error: {error}"));
        }
        if let Some(error) = &battle.reload.error {
            problems.push(format!("Reload error: {error}"));
        }
        for unreadable in &battle.unreadable {
            problems.push(format!("Not drawn: {unreadable}"));
        }
        self.problems.set_text_content(Some(&problems.join("\n")));
        let failed: Vec<&str> = battle
            .data_failures
            .iter()
            .map(|failure| failure.file.as_str())
            .collect();
        let warning = match failed.as_slice() {
            [] => String::new(),
            [file] => format!("Data file {file} failed to load"),
            files => format!(
                "{} data files failed to load: {}",
                files.len(),
                files.join(", ")
            ),
        };
        self.badge.set_text_content(Some(&warning));
        let errors: Vec<String> = battle
            .data_failures
            .iter()
            .map(|failure| format!("{}: {}", failure.file, failure.error))
            .collect();
        // A refused title only loses the hover text.
        let _ = self.badge.set_attribute("title", &errors.join("\n"));
        self.feed.set_text_content(None);
        for line in &battle.feed {
            // A refused line leaves the feed a line short.
            let _ = text_child(
                &self.document,
                &self.feed,
                "div",
                &format!("feed-line {}", line.kind),
                &line.text,
            );
        }
    }

    /// Captions the DM's newest line once, for what is left of its `caption_ms` (its clip and a
    /// beat); the caption fades in and out by itself (`.narration-caption` in `static/index.html`).
    pub fn set_narration(&mut self, narration: Option<&NarrationView>) {
        let Some(line) = narration.filter(|line| line.number != self.caption_number) else {
            return;
        };
        self.caption_number = line.number;
        let left_ms = u64::from(line.caption_ms).saturating_sub(line.age_ms);
        if left_ms == 0 {
            return;
        }
        self.caption.set_text_content(Some(&line.text));
        let style = self.caption.style();
        // A refused property leaves the caption its default length.
        let _ = style.set_property("--caption-ms", &format!("{left_ms}ms"));
        // Restarting the fade: the class comes off, the layout is read, the class goes back on.
        let list = self.caption.class_list();
        let _ = list.remove_1("shown");
        let _ = self.caption.offset_width();
        let _ = list.add_1("shown");
    }

    /// Shows a problem reading the battle (the host unreachable) until the next battle shown.
    pub fn show_connection_problem(&self, problem: &str) {
        self.problems.set_text_content(Some(problem));
    }

    /// The plate of combatant `id`, made and put on the page when it has none yet.
    fn label(&mut self, id: &str) -> Option<&mut Plate> {
        if !self.labels.contains_key(id) {
            let element = element(&self.document, "div", "token-label")?;
            self.document.body()?.append_child(&element).ok()?;
            self.labels.insert(id.to_owned(), Plate::new(element));
        }
        self.labels.get_mut(id)
    }

    /// Dims the plates of the figures `dimmed` names (they stand in the camera's way), and
    /// shows every other whole (`data-in-the-way`).
    pub fn dim_labels(&mut self, dimmed: &BTreeSet<&str>) {
        for (id, plate) in &mut self.labels {
            let dim = dimmed.contains(id.as_str());
            if dim != plate.dimmed {
                plate.dimmed = dim;
                // A refused attribute leaves the plate as it was.
                let _ = if dim {
                    plate.element.set_attribute("data-in-the-way", "")
                } else {
                    plate.element.remove_attribute("data-in-the-way")
                };
            }
        }
    }

    /// Moves each plate over its token, `anchors` giving each combatant's point in metres, for
    /// `frame` on a page `css_width` by `css_height`, and lays the plates out so none covers
    /// another ([`lay_out`]).
    pub fn place_labels(
        &mut self,
        frame: &CameraFrame,
        css_width: f32,
        css_height: f32,
        anchors: &BTreeMap<String, [f32; 3]>,
    ) {
        // Sizes and the panels' places are read before any style is written this frame, so the
        // page lays out at most once for them, and only after a plate's text changed or every
        // few frames.
        self.panels_age += 1;
        if self.panels_age >= PANELS_READ_EVERY {
            self.panels_age = 0;
            self.panels = panel_areas(&self.document);
        }
        for plate in self.labels.values_mut() {
            if plate.size.is_none() && plate.shown {
                let width = plate.element.offset_width() as f32;
                let height = plate.element.offset_height() as f32;
                plate.size = (width > 0.0).then_some([width, height]);
            }
        }
        let mut placed: Vec<(&String, PlateBox)> = Vec::new();
        for (id, plate) in &mut self.labels {
            let style = plate.element.style();
            // The point already stands just over the head (`figures::label_over_head`,
            // `label_over_top`); the plate keeps its gap above it in pixels.
            let anchor = anchors.get(id).copied();
            // A style the element refuses leaves the plate where it was.
            match anchor.and_then(|anchor| frame.project(anchor, css_width, css_height)) {
                Some([x, y]) => {
                    if !plate.shown {
                        let _ = style.set_property("display", "block");
                        plate.shown = true;
                    }
                    let _ = style.set_property("left", &format!("{x:.1}px"));
                    let _ = style.set_property("top", &format!("{y:.1}px"));
                    if (y - plate.order_y).abs() > PLATE_ORDER_PX || plate.order_y.is_nan() {
                        plate.order_y = y;
                    }
                    if let Some(size) = plate.size {
                        placed.push((
                            id,
                            PlateBox {
                                anchor: [x, y],
                                size,
                                rank: plate.rank,
                                order_y: plate.order_y,
                                previous: plate.offset,
                                waited: plate.waited,
                                hidden: plate.crowded,
                            },
                        ));
                    }
                }
                None => {
                    if plate.shown {
                        let _ = style.set_property("display", "none");
                        plate.shown = false;
                    }
                }
            }
        }
        let boxes: Vec<PlateBox> = placed.iter().map(|(_, plate_box)| *plate_box).collect();
        let laid_out = lay_out(&boxes, &self.panels);
        let chosen: Vec<(String, PlateSpot)> = placed
            .iter()
            .zip(laid_out)
            .map(|((id, _), spot)| ((*id).clone(), spot))
            .collect();
        for (id, spot) in chosen {
            if let Some(plate) = self.labels.get_mut(&id) {
                plate.waited = spot.waited;
                plate.apply(spot.offset);
            }
        }
    }
}

/// How much a plate's place matters: the active token's first, then standing tokens, then the
/// downed, whose plates give way and hide when there is no room.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PlateRank {
    Active,
    Standing,
    Down,
}

/// A token's name plate and its layout state, kept between frames.
struct Plate {
    element: HtmlElement,
    /// Its size in CSS pixels, read again after its text changes.
    size: Option<[f32; 2]>,
    rank: PlateRank,
    /// The screen height its layout order goes by (see [`PLATE_ORDER_PX`]).
    order_y: f32,
    /// Its move from its natural place, as last laid out.
    offset: [f32; 2],
    /// Frames in a row a clearly cheaper place was free.
    waited: u16,
    /// The move last written to the page, and whether it was hidden for want of room.
    written: Option<[f32; 2]>,
    crowded: bool,
    shown: bool,
    /// Whether it is dimmed for standing in the camera's way (`dim_labels`).
    dimmed: bool,
}

impl Plate {
    fn new(element: HtmlElement) -> Self {
        Self {
            element,
            size: None,
            rank: PlateRank::Standing,
            order_y: f32::NAN,
            offset: [0.0, 0.0],
            waited: 0,
            written: None,
            crowded: false,
            shown: true,
            dimmed: false,
        }
    }

    /// Writes the plate's move (`--dx`, `--dy`; the page draws a leader line to the token while
    /// it is moved) or fades it out when it found no room (`None`, `data-crowded`: still laid
    /// out, so its size stays readable), only when that changed.
    fn apply(&mut self, offset: Option<[f32; 2]>) {
        // A refused style or attribute leaves the plate as it was.
        let crowded = offset.is_none();
        if crowded != self.crowded {
            self.crowded = crowded;
            let _ = if crowded {
                self.element.set_attribute("data-crowded", "")
            } else {
                self.element.remove_attribute("data-crowded")
            };
        }
        let Some(offset) = offset else {
            return;
        };
        self.offset = offset;
        if self.written == Some(offset) {
            return;
        }
        self.written = Some(offset);
        let style = self.element.style();
        let _ = style.set_property("--dx", &format!("{:.1}px", offset[0]));
        let _ = style.set_property("--dy", &format!("{:.1}px", offset[1]));
        let _ = if offset == [0.0, 0.0] {
            self.element.remove_attribute("data-moved")
        } else {
            self.element.set_attribute("data-moved", "")
        };
    }
}

/// One plate to lay out: its token's point and its size in CSS pixels, its rank, the screen
/// height its order goes by and its move last frame.
#[derive(Debug, Clone, Copy)]
struct PlateBox {
    anchor: [f32; 2],
    size: [f32; 2],
    rank: PlateRank,
    order_y: f32,
    previous: [f32; 2],
    waited: u16,
    /// It was hidden for want of room last frame.
    hidden: bool,
}

/// Where [`lay_out`] put a plate: its move (`None`: hidden for want of room) and its frames
/// waited to come back (see [`PLATE_SETTLE_FRAMES`]).
#[derive(Debug, Clone, Copy)]
struct PlateSpot {
    offset: Option<[f32; 2]>,
    waited: u16,
}

/// The places of the page's shown panels (left, top, width, height in CSS pixels). The panels
/// are fixed and untransformed, so their offsets are their places on the page.
fn panel_areas(document: &Document) -> Vec<[f32; 4]> {
    let Ok(found) = document.query_selector_all(PANELS) else {
        return Vec::new();
    };
    (0..found.length())
        .filter_map(|index| found.item(index)?.dyn_into::<HtmlElement>().ok())
        .map(|panel| {
            [
                panel.offset_left() as f32,
                panel.offset_top() as f32,
                panel.offset_width() as f32,
                panel.offset_height() as f32,
            ]
        })
        .filter(|&[_, _, width, height]| width > 0.0 && height > 0.0)
        .collect()
}

/// Lays name plates out so none covers another, a panel (`panels`) or another token's point: by
/// rank, then nearest the bottom of the screen first, each plate takes a free place among its
/// natural one (centred above its token), rises of half its height and moves to either side. It
/// keeps last frame's place while that is free (see [`PLATE_KEEP_PX`]); otherwise it takes the
/// cheapest place with room to spare ([`PLATE_ROOM_PX`]), or else the cheapest free one. A plate
/// that finds no room is hidden, and comes back once a place with room stayed free for
/// [`PLATE_SETTLE_FRAMES`] frames; the acting token's keeps its natural place. Answers each
/// plate's spot, in `plates`' order.
fn lay_out(plates: &[PlateBox], panels: &[[f32; 4]]) -> Vec<PlateSpot> {
    let mut order: Vec<usize> = (0..plates.len()).collect();
    order.sort_by(|&a, &b| {
        plates[a].rank.cmp(&plates[b].rank).then(
            plates[b]
                .order_y
                .partial_cmp(&plates[a].order_y)
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });
    // The panels and each token's point (the leader's end) are taken from the start.
    let mut taken: Vec<[f32; 4]> = panels.to_vec();
    taken.extend(plates.iter().map(|plate| {
        [
            plate.anchor[0] - PLATE_POINT_PX / 2.0,
            plate.anchor[1] - 2.0,
            PLATE_POINT_PX,
            PLATE_POINT_PX,
        ]
    }));
    let mut spots = vec![
        PlateSpot {
            offset: None,
            waited: 0
        };
        plates.len()
    ];
    for index in order {
        let plate = plates[index];
        let [width, height] = plate.size;
        let area = |[dx, dy]: [f32; 2]| {
            [
                plate.anchor[0] + dx - width / 2.0,
                plate.anchor[1] - PLATE_GAP_PX + dy - height,
                width,
                height,
            ]
        };
        let free = |offset: [f32; 2], pad: f32| {
            let [left, top, width, height] = area(offset);
            top >= pad
                && taken
                    .iter()
                    .all(|&[other_left, other_top, other_width, other_height]| {
                        left + width + pad <= other_left
                            || other_left + other_width + pad <= left
                            || top + height + pad <= other_top
                            || other_top + other_height + pad <= top
                    })
        };
        let cost = |[dx, dy]: [f32; 2]| dy.abs() + dx.abs() * PLATE_SIDE_COST;
        let (lifts, sides) = if plate.rank == PlateRank::Down {
            (PLATE_MAX_LIFTS_DOWN, [0.0, 0.0, 0.0])
        } else {
            (PLATE_MAX_LIFTS, [0.0, -width * 0.75, width * 0.75])
        };
        let cheapest = |pad: f32| {
            let mut best: Option<[f32; 2]> = None;
            for lift in 0..=lifts {
                // Plus zero, so the natural place is 0 and not -0.
                let dy = -f32::from(lift) * height / 2.0 + 0.0;
                for dx in sides {
                    let offset = [dx, dy];
                    if best.is_none_or(|best| cost(offset) < cost(best)) && free(offset, pad) {
                        best = Some(offset);
                    }
                }
            }
            best
        };
        let roomy = cheapest(PLATE_PAD_PX + PLATE_ROOM_PX);
        let spot = if plate.hidden {
            // A hidden plate comes back once a place with room stayed free for a while.
            match roomy {
                Some(offset) if plate.waited + 1 >= PLATE_SETTLE_FRAMES => PlateSpot {
                    offset: Some(offset),
                    waited: 0,
                },
                Some(_) => PlateSpot {
                    offset: None,
                    waited: plate.waited + 1,
                },
                None => PlateSpot {
                    offset: None,
                    waited: 0,
                },
            }
        } else if free(plate.previous, PLATE_PAD_PX) {
            match roomy {
                Some(better) if cost(better) + PLATE_KEEP_PX < cost(plate.previous) => {
                    let waited = plate.waited + 1;
                    if waited >= PLATE_SETTLE_FRAMES {
                        PlateSpot {
                            offset: Some(better),
                            waited: 0,
                        }
                    } else {
                        PlateSpot {
                            offset: Some(plate.previous),
                            waited,
                        }
                    }
                }
                _ => PlateSpot {
                    offset: Some(plate.previous),
                    waited: 0,
                },
            }
        } else {
            let offset = match roomy.or_else(|| cheapest(PLATE_PAD_PX)) {
                Some(offset) => Some(offset),
                None if plate.rank != PlateRank::Active => None,
                None => Some([0.0, 0.0]),
            };
            PlateSpot { offset, waited: 0 }
        };
        if let Some(offset) = spot.offset {
            taken.push(area(offset));
        }
        spots[index] = spot;
    }
    spots
}

/// Fills a token's name plate: name and class, hit points (and temporary ones) with a bar, then
/// the conditions and death saves; a downed token's plate holds only its name and its state. The
/// plate's classes carry the side, the turn and whether the token is down.
fn fill_label(document: &Document, label: &HtmlElement, combatant: &CombatantView, active: bool) {
    let mut classes = format!("token-label {}", combatant.side.key());
    if active {
        classes.push_str(" active");
    }
    if combatant.hit_points <= 0 {
        classes.push_str(" down");
    }
    label.set_class_name(&classes);
    label.set_text_content(None);
    // A refused part leaves the plate without it.
    let _ = fill_label_parts(document, label, combatant);
}

fn fill_label_parts(
    document: &Document,
    label: &HtmlElement,
    combatant: &CombatantView,
) -> Option<()> {
    let top = element(document, "div", "token-top")?;
    text_child(document, &top, "span", "token-name", &combatant.name)?;
    if combatant.hit_points <= 0 {
        // A downed token's plate is compact: its name and its state.
        let state = match combatant.death_saves {
            Some((successes, failures)) => format!("down, saves {successes}/{failures}"),
            None if combatant.conditions.iter().any(|key| key == "dead") => {
                "\u{2620}\u{fe0e} dead".to_owned()
            }
            None => "down".to_owned(),
        };
        text_child(document, &top, "span", "token-state", &state)?;
        label.append_child(&top).ok()?;
        return Some(());
    }
    // A hero's kind is its class (the rules' `Combatant.kind`).
    if combatant.side == Side::Heroes {
        text_child(
            document,
            &top,
            "span",
            "token-kind",
            &words(&combatant.kind),
        )?;
    }
    let mut points = format!("{}/{}", combatant.hit_points, combatant.maximum);
    if combatant.temporary > 0 {
        points.push_str(&format!(" +{}", combatant.temporary));
    }
    text_child(document, &top, "span", "token-hp", &points)?;
    label.append_child(&top).ok()?;
    let (share, health) = health_of(combatant.hit_points, combatant.maximum);
    let bar = element(document, "div", "token-bar")?;
    let fill = element(document, "div", &format!("token-fill {health}"))?;
    fill.style()
        .set_property("width", &format!("{:.1}%", share * 100.0))
        .ok()?;
    bar.append_child(&fill).ok()?;
    label.append_child(&bar).ok()?;
    let mut notes: Vec<String> = combatant.conditions.iter().map(|key| words(key)).collect();
    if let Some((successes, failures)) = combatant.death_saves {
        notes.push(format!("death saves {successes} passed, {failures} failed"));
    }
    if !notes.is_empty() {
        text_child(document, label, "div", "token-notes", &notes.join(", "))?;
    }
    Some(())
}

/// Elements the hud made are removed with it.
impl Drop for Hud {
    fn drop(&mut self) {
        for plate in self.labels.values() {
            plate.element.remove();
        }
        self.feed.remove();
        self.banner.root.remove();
    }
}
