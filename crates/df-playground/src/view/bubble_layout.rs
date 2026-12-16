//! Keeping the anchored bubbles clear of the screen's chrome and of each other.
//!
//! The shared screen draws a bubble over its character's head in the world layer, where the camera
//! moves it. This module measures what the browser laid out (the bubbles, and the chrome that must
//! stay clear: logo, title bar, pills, status chip, caption bars, party strip, markers), asks
//! `bubble_place` where each bubble goes and writes the answer as the bubble's own style and tail
//! side. It decides nothing itself.
//!
//! Everything is measured in the stage's layout pixels. A bubble keeps one size on the screen
//! (`--cam-scale`), so its measured box is already a screen box; a character's head is mapped
//! through the camera's resting framing, so the answer is for where the camera will rest, and the
//! bubble then travels with its head during a glide. The page asks for a placement only when the
//! bubbles, the layout of the stage or the camera's framing changed, never every frame; a bubble
//! that fits where it is stays, and a placement that did not change writes nothing.

use std::collections::{HashMap, HashSet};

use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Element, HtmlElement};

use crate::bubble_place::{
    BubbleRequest, BubbleSide, Choice, Clearance, Rect, WorldBox, anchor_on_stage, class_for_side,
    place_bubbles, placed_style,
};
use crate::camera::Framing;
use crate::clues::{board_covers, clue_board_should_hide};
use crate::dom::{js_message, set_style};
use crate::kit::speech::TailSide;
use crate::lobby::model::TAIL_INSET_PERCENT;
use crate::page_log::{note_error, now_ms, with_log};
use crate::timeline::ErrorSource;

/// The bubbles of the world layer that are anchored to a character.
const BUBBLES: &str = ".tv-anchors .rp-bubble[data-character]";

/// The outlines of the speaking characters.
const OUTLINES: &str = ".tv-anchors .rp-outline[data-character]";

/// The narration and the caption bar: what the clue board must not cover.
const LOWER_THIRD: &str = ".tv-caption, .kit-caption";

/// The chrome that stays clear of the bubbles: the logo, the place name, the scene's title banner,
/// the top bar's pills, the story's chip and line, the status chip, the caption bars, the party
/// strip, the markers and the clue board.
const KEEP_OUT: &str = ".kit-brand, .tv-place, .rp-title-wrap, .tb-pills, .tv-status, \
                       .tv-caption, .kit-caption, .tv-party, .rp-marker, .tv-clues .kit-clues, \
                       .tv-story .kit-chip, .tv-story .kit-progress, .tv-inset-card, \
                       [data-lua-ui-block=\"world_clock_badge\"]";

/// The room a bubble narrower than its frame keeps beyond its words, in layout pixels.
const BUBBLE_ROOM_PX: i32 = 2;
/// The least distance to the stage's edge, as a fraction of its width.
const MARGIN_OF_WIDTH: f32 = 0.004;
/// The least distance to the chrome and to another bubble, as a fraction of the stage's width.
const GAP_OF_WIDTH: f32 = 0.006;
/// How far under a head a bubble with its tail up stops, as a fraction of the stage's width.
const DROP_OF_WIDTH: f32 = 0.006;
/// A tail that moved less than this along its box (a fraction of its width) did not move.
const SAME_TIP: f32 = 0.02;
/// The camera's zoom must change by this much before the bubbles are placed again.
const FRAMING_SCALE_STEP: f32 = 0.01;
/// The camera's offset, in percent of the stage, must change by this much.
const FRAMING_OFFSET_STEP: f32 = 0.5;

/// What the page keeps of the bubbles' placement between draws.
#[derive(Default)]
pub struct BubbleLayout {
    /// The side and tail of each character's bubble as last decided.
    chosen: HashMap<String, Choice>,
    /// What each character's bubble showed when last placed: its kind and its words. A bubble the
    /// page draws again with the same content is not new, so it does not pop in a second time.
    shown: HashMap<String, (bool, String)>,
    /// The characters whose outline was drawn when last placed, so an outline drawn again for the
    /// same speaker does not fade in a second time.
    outlined: HashSet<String>,
    /// The framing the bubbles were last placed for.
    framing: Option<Framing>,
}

/// A bubble as the page measured it.
struct Measured {
    element: Element,
    character: String,
    world: WorldBox,
    request: BubbleRequest,
}

impl BubbleLayout {
    /// Whether `framing` is far enough from the one the bubbles were placed for to place them
    /// again. A camera that follows a moving figure moves a little at a time: the bubbles wait
    /// until it has moved a step.
    pub fn framing_moved(&self, framing: &Framing) -> bool {
        self.framing.is_none_or(|placed| {
            (placed.scale - framing.scale).abs() >= FRAMING_SCALE_STEP
                || (placed.x_percent - framing.x_percent).abs() >= FRAMING_OFFSET_STEP
                || (placed.y_percent - framing.y_percent).abs() >= FRAMING_OFFSET_STEP
        })
    }

    /// Places the anchored bubbles of `stage` for the camera resting at `framing`. A stage the
    /// browser has not laid out (not on the page yet) is left for a later call.
    pub fn place(&mut self, stage: &Element, framing: &Framing) -> Result<(), JsValue> {
        let width = stage.client_width() as f32;
        let height = stage.client_height() as f32;
        let drawn_width = stage
            .dyn_ref::<HtmlElement>()
            .map_or(0, HtmlElement::offset_width);
        if width <= 0.0 || height <= 0.0 || drawn_width <= 0 {
            return Ok(());
        }
        self.framing = Some(*framing);
        let screen = stage.get_bounding_client_rect();
        let zoom = screen.width() as f32 / drawn_width as f32;
        let border = (stage.client_left() as f32, stage.client_top() as f32);
        let to_stage = |rect: &web_sys::DomRect| {
            Rect::new(
                (rect.left() - screen.left()) as f32 / zoom - border.0,
                (rect.top() - screen.top()) as f32 / zoom - border.1,
                rect.width() as f32 / zoom,
                rect.height() as f32 / zoom,
            )
        };
        let faces = all_faces(stage, framing, (width, height));
        let bubbles = self.measure_bubbles(stage, framing, (width, height))?;
        if bubbles.is_empty() {
            self.chosen.clear();
            self.settle_repeats(&bubbles);
            self.settle_outlines(stage)?;
            return settle_overlays(stage, &to_stage, &faces, width);
        }
        let mut keep_out = Vec::new();
        let chrome = stage.query_selector_all(KEEP_OUT)?;
        for index in 0..chrome.length() {
            let Some(item) = chrome
                .item(index)
                .and_then(|node| node.dyn_into::<Element>().ok())
            else {
                continue;
            };
            let rect = to_stage(&item.get_bounding_client_rect());
            if rect.width > 0.5 && rect.height > 0.5 {
                keep_out.push(rect);
            }
        }
        let clearance = Clearance {
            margin: width * MARGIN_OF_WIDTH,
            gap: width * GAP_OF_WIDTH,
            drop: width * DROP_OF_WIDTH,
        };
        let requests: Vec<BubbleRequest> = bubbles
            .iter()
            .map(|bubble| bubble.request.clone())
            .collect();
        let stage_rect = Rect::new(0.0, 0.0, width, height);
        let placements = place_bubbles(&stage_rect, &requests, &keep_out, &faces, clearance);
        self.settle_repeats(&bubbles);
        self.settle_outlines(stage)?;
        let mut used = vec![false; bubbles.len()];
        let mut present = HashMap::new();
        for placement in placements {
            let Some(index) = bubbles
                .iter()
                .enumerate()
                .position(|(slot, bubble)| !used[slot] && bubble.character == placement.id)
            else {
                continue;
            };
            used[index] = true;
            let bubble = &bubbles[index];
            self.apply(bubble, &placement, clearance.drop)?;
            present.insert(placement.id.clone(), placement.choice());
        }
        self.chosen = present;
        settle_overlays(stage, &to_stage, &faces, width)
    }

    /// Marks the bubbles that show what their character's bubble already showed as settled, so
    /// the pop-in (`rp-bubble-in`) plays once per new bubble and not each time the layer is drawn
    /// again for another character's cue; then remembers what is shown now.
    // TODO(DEV-12): a browser-target test that a bubble drawn again with the same content is
    // marked settled and a changed one is not.
    fn settle_repeats(&mut self, bubbles: &[Measured]) {
        let mut shown = HashMap::with_capacity(bubbles.len());
        for bubble in bubbles {
            let classes = crate::dom::class_attribute(&bubble.element);
            let has = |wanted: &str| classes.split_whitespace().any(|class| class == wanted);
            let content = (
                has("rp-tone-thought"),
                bubble.element.text_content().unwrap_or_default(),
            );
            if self.shown.get(&bubble.character) == Some(&content) && !has("rp-settled") {
                bubble
                    .element
                    .set_class_name(&format!("{classes} rp-settled"));
            }
            shown.insert(bubble.character.clone(), content);
        }
        self.shown = shown;
    }

    /// Marks the outlines of the characters that were already outlined as settled, then
    /// remembers who is outlined now.
    fn settle_outlines(&mut self, stage: &Element) -> Result<(), JsValue> {
        let found = stage.query_selector_all(OUTLINES)?;
        let mut outlined = HashSet::with_capacity(found.length() as usize);
        for index in 0..found.length() {
            let Some(element) = found
                .item(index)
                .and_then(|node| node.dyn_into::<Element>().ok())
            else {
                continue;
            };
            let Some(character) = element.get_attribute("data-character") else {
                continue;
            };
            if self.outlined.contains(&character) {
                let classes = crate::dom::class_attribute(&element);
                if !classes
                    .split_whitespace()
                    .any(|class| class == "rp-settled")
                {
                    element.set_class_name(&format!("{classes} rp-settled"));
                }
            }
            outlined.insert(character);
        }
        self.outlined = outlined;
        Ok(())
    }

    /// Reads every anchored bubble of `stage`: where its head is on the stage for `framing`, how
    /// large it is and where it was last placed.
    fn measure_bubbles(
        &self,
        stage: &Element,
        framing: &Framing,
        (width, height): (f32, f32),
    ) -> Result<Vec<Measured>, JsValue> {
        let found = stage.query_selector_all(BUBBLES)?;
        let mut bubbles = Vec::new();
        for index in 0..found.length() {
            let Some(element) = found
                .item(index)
                .and_then(|node| node.dyn_into::<Element>().ok())
            else {
                continue;
            };
            let (Some(character), Some(tip_x), Some(tip_y), Some(width_permille), Some(lean)) = (
                element.get_attribute("data-character"),
                number(&element, "data-tip-x"),
                number(&element, "data-tip-y"),
                number(&element, "data-width"),
                number(&element, "data-lean"),
            ) else {
                continue;
            };
            let Some(drawn) = element.dyn_ref::<HtmlElement>() else {
                continue;
            };
            let drawn_width = drawn.offset_width();
            let drawn_height = drawn.offset_height() as f32;
            let thought = crate::dom::class_attribute(&element).contains("rp-tone-thought");
            // The kit bubble inside the frame is as wide as its words (at most the frame): that
            // width is measured, so the box is the bubble's and its tail stays on the head. A
            // bubble narrower than its frame keeps a little room, so it does not wrap again once
            // the frame is cut to it. The thinking cue is as wide as its dots.
            let cue_width = element
                .query_selector(".kit-bubble")
                .ok()
                .flatten()
                .and_then(|cue| cue.dyn_into::<HtmlElement>().ok())
                .map(|cue| {
                    let measured = cue.offset_width();
                    let room = if thought || measured >= drawn_width {
                        0
                    } else {
                        BUBBLE_ROOM_PX
                    };
                    (measured + room) as f32
                });
            let tip = (permille(tip_x), permille(tip_y));
            let (anchor_x, anchor_y) = anchor_on_stage(tip, framing, width, height);
            let lean = lean / 100.0;
            let face_permille = element
                .get_attribute("data-face")
                .and_then(|text| face_of(&text))
                .unwrap_or((tip.0, tip.1, tip.0, tip.1));
            let face = face_on_stage(face_permille, framing, (width, height));
            let beside = !thought;
            let request = BubbleRequest {
                id: character.clone(),
                anchor_x,
                anchor_y,
                width: cue_width.unwrap_or(drawn_width as f32),
                height: drawn_height,
                preferred_tip: lean,
                previous: self.chosen.get(&character).copied(),
                face,
                beside,
            };
            bubbles.push(Measured {
                world: WorldBox {
                    tip_x_permille: tip.0,
                    tip_y_permille: tip.1,
                    width_permille: cue_width.map_or(permille(width_permille), |cue| {
                        permille(cue * 1000.0 / width)
                    }),
                    drop_px: 0.0,
                    root_inset_percent: f32::from(TAIL_INSET_PERCENT),
                    face_permille,
                    height_px: drawn_height,
                },
                element,
                character,
                request,
            });
        }
        Ok(bubbles)
    }

    /// Writes a bubble's place when it differs from what the element shows, and notes on the page's
    /// timeline a bubble that is new or changed its side or tail.
    fn apply(
        &self,
        bubble: &Measured,
        placement: &crate::bubble_place::Placement,
        drop_px: f32,
    ) -> Result<(), JsValue> {
        let world = WorldBox {
            drop_px,
            ..bubble.world
        };
        let marker = format!(
            "{}:{:.3}:{:.1}",
            placement.side.key(),
            placement.tip_fraction,
            drop_px
        );
        if bubble.element.get_attribute("data-placed").as_deref() != Some(marker.as_str()) {
            set_style(
                &bubble.element,
                &placed_style(&world, placement.side, placement.tip_fraction),
            )?;
            bubble.element.set_attribute(
                "class",
                &class_for_side(
                    &crate::dom::class_attribute(&bubble.element),
                    placement.side,
                ),
            )?;
            follow_side(&bubble.element, placement.side)?;
            bubble.element.set_attribute("data-placed", &marker)?;
        }
        let before = self.chosen.get(&bubble.character);
        let changed = before.is_none_or(|choice| {
            choice.side != placement.side
                || (choice.tip_fraction - placement.tip_fraction).abs() > SAME_TIP
        });
        if changed {
            let moved = before.is_some();
            let (character, side) = (placement.id.as_str(), placement.side);
            let now = now_ms();
            with_log(|log| log.note_bubble(character, side, moved, now));
        }
        Ok(())
    }
}

/// Sets the kit bubble inside `frame` to the tail shape of the side the layout chose, so the tail
/// leaves the edge the frame's own classes name. A thinking cue has no tail edge and stays as is.
fn follow_side(frame: &Element, side: BubbleSide) -> Result<(), JsValue> {
    let Some(shape) = frame.query_selector(".kit-bubble:not(.kit-thought)")? else {
        return Ok(());
    };
    let tail = match side {
        BubbleSide::AboveHead => TailSide::Below,
        BubbleSide::BelowHead => TailSide::Above,
        BubbleSide::LeftOfFace => TailSide::Right,
        BubbleSide::RightOfFace => TailSide::Left,
    };
    let classes = crate::dom::class_attribute(&shape);
    let tail_class = tail.key();
    let mut next =
        String::with_capacity(classes.len() + "kit-shape-tail-".len() + tail_class.len() + 1);
    for class in classes.split_whitespace() {
        if !class.starts_with("kit-shape-tail-") {
            if !next.is_empty() {
                next.push(' ');
            }
            next.push_str(class);
        }
    }
    if !next.is_empty() {
        next.push(' ');
    }
    next.push_str("kit-shape-tail-");
    next.push_str(tail_class);
    shape.set_attribute("class", &next)
}

/// Horizontal shift applied when `.tv-party` dodges a colliding speech bubble (28cqw in CSS).
const PARTY_DODGE_FRACTION: f32 = 0.28;

/// Settles all four overlays (clue board, story mark, inventory panel, and party strip) in a
/// single read-then-write pass: every DOM query and `getBoundingClientRect` runs once before any
/// class mutation so the browser never suffers interleaved forced reflows.
fn settle_overlays(
    stage: &Element,
    to_stage: &dyn Fn(&web_sys::DomRect) -> Rect,
    faces: &[Rect],
    stage_width: f32,
) -> Result<(), JsValue> {
    // Phase 1: batch all DOM queries and layout reads.
    let clue_layer = stage.query_selector(".tv-clues")?;
    let clue_board = match &clue_layer {
        Some(layer) => layer.query_selector(".kit-clues")?,
        None => None,
    };
    let story_layer = stage.query_selector(".tv-story")?;
    let inventory_layer = stage.query_selector(".tv-inventory")?;
    let party = stage.query_selector(".tv-party")?;

    let needs_lower_third =
        clue_board.is_some() || story_layer.is_some() || inventory_layer.is_some();
    let lower_third = if needs_lower_third {
        rects_of(stage, LOWER_THIRD, to_stage)?
    } else {
        Vec::new()
    };

    let (clue_folded, clue_currently_hidden) = if let Some(layer) = &clue_layer {
        if clue_board.is_some() {
            let classes = crate::dom::class_attribute(layer);
            let folded = classes.split_whitespace().any(|c| c == "clue-shut")
                || stage.query_selector(".kit-tc")?.is_some();
            let hidden = classes.split_whitespace().any(|c| c == "clue-hidden");
            (folded, hidden)
        } else {
            (false, false)
        }
    } else {
        (false, false)
    };

    let needs_bubbles =
        clue_folded || story_layer.is_some() || inventory_layer.is_some() || party.is_some();
    let bubbles = if needs_bubbles {
        rects_of(stage, BUBBLES, to_stage)?
    } else {
        Vec::new()
    };

    let clue_board_rect = clue_board
        .as_ref()
        .map(|board| to_stage(&board.get_bounding_client_rect()));
    let clue_rect = clue_board_rect.filter(|rect| rect.width > 0.5 && rect.height > 0.5);

    let story_marks = match &story_layer {
        Some(layer) => rects_of(layer, ".kit-chip, .kit-progress", to_stage)?,
        None => Vec::new(),
    };
    let inventory_story_marks = if inventory_layer.is_some() && story_layer.is_none() {
        rects_of(
            stage,
            ".tv-story .kit-chip, .tv-story .kit-progress",
            to_stage,
        )?
    } else {
        Vec::new()
    };
    let inventory_panels = match &inventory_layer {
        Some(layer) => rects_of(layer, ".kit-ledger", to_stage)?,
        None => Vec::new(),
    };

    let party_avoid_speakers = if party.is_some() {
        rects_of(stage, ".kit-speaker", to_stage)?
    } else {
        Vec::new()
    };
    let party_state = if let Some(party_el) = &party {
        let classes = crate::dom::class_attribute(party_el);
        let shift = stage_width * PARTY_DODGE_FRACTION;
        let current_shift = if classes.split_whitespace().any(|c| c == "party-dodge-left") {
            -shift
        } else if classes.split_whitespace().any(|c| c == "party-dodge-right") {
            shift
        } else {
            0.0
        };
        let raw = to_stage(&party_el.get_bounding_client_rect());
        Some((raw, shift, current_shift))
    } else {
        None
    };

    // Phase 2: pure geometric decisions in memory.
    let clue_hidden = clue_board_rect.as_ref().map(|board_rect| {
        let mut boxes = lower_third.clone();
        if clue_folded {
            boxes.extend_from_slice(&bubbles);
        }
        clue_board_should_hide(
            board_rect,
            faces,
            &boxes,
            clue_folded,
            clue_currently_hidden,
        )
    });

    let story_hidden = if story_layer.is_some() {
        let mut boxes = Vec::with_capacity(
            lower_third.len() + bubbles.len() + usize::from(clue_rect.is_some()),
        );
        boxes.extend_from_slice(&lower_third);
        boxes.extend_from_slice(&bubbles);
        if let Some(rect) = clue_rect {
            boxes.push(rect);
        }
        Some(
            story_marks
                .iter()
                .any(|mark| board_covers(mark, faces, &boxes)),
        )
    } else {
        None
    };

    let inventory_hidden = if inventory_layer.is_some() {
        let story_obstacles = if story_layer.is_some() {
            &story_marks
        } else {
            &inventory_story_marks
        };
        let mut boxes = Vec::with_capacity(
            lower_third.len()
                + bubbles.len()
                + usize::from(clue_rect.is_some())
                + story_obstacles.len(),
        );
        boxes.extend_from_slice(&lower_third);
        boxes.extend_from_slice(&bubbles);
        if let Some(rect) = clue_rect {
            boxes.push(rect);
        }
        boxes.extend_from_slice(story_obstacles);
        Some(
            inventory_panels
                .iter()
                .any(|panel| board_covers(panel, faces, &boxes)),
        )
    } else {
        None
    };

    let party_classes = party_state.and_then(|(raw, shift, current_shift)| {
        if bubbles.is_empty() && party_avoid_speakers.is_empty() {
            return Some((false, false, false));
        }
        if raw.width <= 0.5 || raw.height <= 0.5 {
            return None;
        }
        let home = Rect::new(raw.left - current_shift, raw.top, raw.width, raw.height);
        let overlap_area = |candidate: &Rect| -> f32 {
            let cand_right = candidate.left + candidate.width;
            let cand_bottom = candidate.top + candidate.height;
            bubbles
                .iter()
                .chain(party_avoid_speakers.iter())
                .map(|bubble| {
                    let x = (cand_right.min(bubble.left + bubble.width)
                        - candidate.left.max(bubble.left))
                    .max(0.0);
                    let y = (cand_bottom.min(bubble.top + bubble.height)
                        - candidate.top.max(bubble.top))
                    .max(0.0);
                    x * y
                })
                .sum()
        };
        if overlap_area(&home) <= 1.0 {
            return Some((false, false, false));
        }
        let left_rect = Rect::new(home.left - shift, home.top, home.width, home.height);
        let right_rect = Rect::new(home.left + shift, home.top, home.width, home.height);
        let left_overlap = overlap_area(&left_rect);
        let right_overlap = overlap_area(&right_rect);
        let left_fits = left_rect.left >= 0.0;
        let right_fits = right_rect.left + right_rect.width <= stage_width;
        Some(match (left_fits, right_fits) {
            (true, true) => {
                let dodge_left = left_overlap <= right_overlap;
                (dodge_left, !dodge_left, false)
            }
            (true, false) => (true, false, false),
            (false, true) => (false, true, false),
            (false, false) => (false, false, true),
        })
    });

    // Phase 3: batch all DOM class writes.
    if let (Some(layer), Some(covers)) = (&clue_layer, clue_hidden) {
        set_class(layer, "clue-hidden", covers)?;
    }
    if let (Some(layer), Some(covers)) = (&story_layer, story_hidden) {
        set_class(layer, "story-hidden", covers)?;
    }
    if let (Some(layer), Some(covers)) = (&inventory_layer, inventory_hidden) {
        set_class(layer, "inventory-hidden", covers)?;
    }
    if let (Some(party_el), Some((left, right, hide))) = (&party, party_classes) {
        set_class(party_el, "party-dodge-left", left)?;
        set_class(party_el, "party-dodge-right", right)?;
        set_class(party_el, "party-dodge-hide", hide)?;
    }
    Ok(())
}

/// The boxes of the elements of `stage` that match `selector`, on the stage.
fn rects_of(
    stage: &Element,
    selector: &str,
    to_stage: &dyn Fn(&web_sys::DomRect) -> Rect,
) -> Result<Vec<Rect>, JsValue> {
    let found = stage.query_selector_all(selector)?;
    let mut rects = Vec::new();
    for index in 0..found.length() {
        if let Some(item) = found
            .item(index)
            .and_then(|node| node.dyn_into::<Element>().ok())
        {
            let rect = to_stage(&item.get_bounding_client_rect());
            if rect.width > 0.5 && rect.height > 0.5 {
                rects.push(rect);
            }
        }
    }
    Ok(rects)
}

/// Adds `name` to `element`'s classes, or takes it away, writing only a change.
fn set_class(element: &Element, name: &str, on: bool) -> Result<(), JsValue> {
    let current = crate::dom::class_attribute(element);
    if current.split_whitespace().any(|class| class == name) == on {
        return Ok(());
    }
    let mut next = String::with_capacity(current.len() + name.len() + 1);
    for class in current.split_whitespace() {
        if class != name {
            if !next.is_empty() {
                next.push(' ');
            }
            next.push_str(class);
        }
    }
    if on {
        if !next.is_empty() {
            next.push(' ');
        }
        next.push_str(name);
    }
    element.set_attribute("class", &next)
}

/// The faces of every named character of `stage`'s bubble layer, on the stage.
fn all_faces(stage: &Element, framing: &Framing, size: (f32, f32)) -> Vec<Rect> {
    let Ok(Some(layer)) = stage.query_selector(".tv-world-top") else {
        return Vec::new();
    };
    layer
        .get_attribute("data-faces")
        .map(|text| {
            text.split(';')
                .filter_map(face_of)
                .map(|face| face_on_stage(face, framing, size))
                .collect()
        })
        .unwrap_or_default()
}

/// A face as `left,top,right,bottom` thousandths of the stage (`roleplay::face_text`).
fn face_of(text: &str) -> Option<(u16, u16, u16, u16)> {
    let mut parts = text.split(',').map(|part| part.trim().parse::<u16>());
    let face = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    parts.next().is_none().then_some(face)
}

/// A face (thousandths of the stage) as a box on the stage under the camera's resting framing.
fn face_on_stage(
    face: (u16, u16, u16, u16),
    framing: &Framing,
    (width, height): (f32, f32),
) -> Rect {
    let (left, top) = anchor_on_stage((face.0, face.1), framing, width, height);
    let (right, bottom) = anchor_on_stage((face.2, face.3), framing, width, height);
    Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0))
}

/// A whole-number attribute of `element`, as a number.
fn number(element: &Element, name: &str) -> Option<f32> {
    element.get_attribute(name)?.parse().ok()
}

/// Thousandths of the screen from an attribute's number.
fn permille(value: f32) -> u16 {
    value.round().clamp(0.0, 1000.0) as u16
}

/// Notes a failure to place the bubbles: a draw that cannot finish is shown in the console and
/// the page's log, not hidden.
pub fn log_failure(error: &JsValue) {
    let message = format!("could not place the bubbles: {}", js_message(error));
    web_sys::console::error_1(&JsValue::from_str(&message));
    note_error(ErrorSource::Stage, &message);
}
