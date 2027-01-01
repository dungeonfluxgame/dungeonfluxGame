//! The shared screen: a stage with figures at their canvas positions, a caption, a status banner
//! and the party strip.
//!
//! It turns a `TvScene` and the chosen controls into page elements, and nothing else: all the
//! wording and timing come from `copy`, all the geometry from `layout`, every colour passes
//! `style::css_color` before it reaches a style and every style of a figure or the camera is made
//! from numbers by `figure` and `motion_style`. The screen is built once as a shell of named
//! pieces (`Part`); a piece is drawn into its slot and drawn again alone when only it changed. The
//! figures and the camera are not pieces: they move in place, frame by frame, and this module keeps
//! what it needs to touch only what changed.

use std::cell::RefCell;
use std::collections::HashMap;

use wasm_bindgen::prelude::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Element, Event, HtmlElement, HtmlImageElement};

use crate::camera::{Framing, clamped_zoom, zoom_ceiling_under};
use crate::continuity::CameraPlan;
use crate::controls::{Controls, ZoomLimit};
use crate::dom::{
    append, element, js_message, now_ms, picture, set_style, text_element, with_continuity,
};
use crate::draw_plan::Part;
use crate::figure::{
    FigureLook, figure_mood, figure_pose_changed, figure_speaking, figure_style, first_turn,
    label_style, next_turn,
};
use crate::fixture::{Camera, ElementShape, ElementView, Status, TvScene};
use crate::image_layout::{ImageLayout, region_target_elements};
use crate::kit::KitPanels;
use crate::kit::narration::Narration;
use crate::kit::status::StatusChip;
use crate::limits::MAXIMUM_ZOOM_PERCENT;
use crate::media::{MediaKind, media_kind};
use crate::motion_style::{CameraAction, CameraDrawn, camera_action, camera_style};
use crate::overlay::NarrationBox;
use crate::path::media_file;
use crate::plate_fit::{PlateFit, set_stage_frame_size, stage_frame_size};
use crate::role::PageRole;
use crate::scene::{StoryboardBoard, StoryboardInset, VisualDisplayMode};
use crate::view::bubble_layout::BubbleLayout;
use crate::view::kit::{kit_button_box, kit_card, kit_empty_block};

/// The parts of the shared screen, in the order they are drawn.
pub const PARTS: [Part; 19] = [
    Part::TvBackdrop,
    Part::TvGrid,
    Part::TvSam,
    Part::TvAnchors,
    Part::TvPlace,
    Part::TvCard,
    Part::TvStoryboard,
    Part::TvPanels,
    Part::TvStatus,
    Part::TvPills,
    Part::TvCaption,
    Part::TvParty,
    Part::TvClues,
    Part::TvStory,
    Part::TvInventory,
    Part::TvRoll,
    Part::TvTitle,
    Part::TvShownClue,
    Part::TvBattle,
];

fn figure_class(shape: ElementShape, pose_transition: bool) -> &'static str {
    match (shape, pose_transition) {
        (ElementShape::Circle, false) => "figure figure-circle",
        (ElementShape::Circle, true) => "figure figure-circle is-pose-transition",
        (ElementShape::Rect, false) => "figure figure-rect",
        (ElementShape::Rect, true) => "figure figure-rect is-pose-transition",
    }
}

/// A figure on the page and what was last written to it, so a frame in which nothing it depends on
/// changed writes nothing.
struct FigureNode {
    element: Element,
    label: Element,
    look: FigureLook,
    turn: i64,
    shape: ElementShape,
    kind: String,
    label_text: String,
    /// The portrait picture, when the figure has one, and the media name it shows.
    portrait: Option<(Element, String)>,
    /// Server-supplied presentational mood token last written to `data-mood`.
    mood: Option<String>,
    /// Server-supplied presentational speaking flag last written to `data-speaking`.
    speaking: bool,
    /// Whether the `is-pose-transition` class is currently present on `element`.
    pose_transition: bool,
    /// Monotonic counter written to `data-pose-tick` on each in-place pose image swap.
    pose_tick: u64,
    /// The frame this figure was last found in, so figures that are gone can be told.
    frame: u64,
}

/// The figures on one stage, found by the id of the element each one draws.
#[derive(Default)]
struct Figures {
    nodes: HashMap<String, FigureNode>,
    frame: u64,
}

impl Figures {
    /// Makes the figures in `layer` match `items`: new ones are added, gone ones are removed, and
    /// the rest are updated in place, only where something changed. No id is copied for a figure
    /// that is already there.
    fn sync(
        &mut self,
        document: &Document,
        layer: &Element,
        items: &[ElementView],
    ) -> Result<(), JsValue> {
        self.frame += 1;
        for item in items {
            match self.nodes.get_mut(item.id.as_str()) {
                Some(node) => update_figure(document, node, item, self.frame)?,
                None => {
                    let node = new_figure(document, item, self.frame)?;
                    append(layer, &node.element)?;
                    self.nodes.insert(item.id.clone(), node);
                }
            }
        }
        let frame = self.frame;
        self.nodes.retain(|_, node| {
            let kept = node.frame == frame;
            if !kept {
                node.element.remove();
            }
            kept
        });
        Ok(())
    }
}

fn new_figure(document: &Document, item: &ElementView, frame: u64) -> Result<FigureNode, JsValue> {
    let element = element(document, "div", figure_class(item.shape, false))?;
    element.set_attribute("data-id", &item.id)?;
    let turn = first_turn(item);
    set_style(&element, &figure_style(item, turn))?;
    element.set_attribute("title", &format!("{} ({})", item.id, item.kind))?;
    let label = text_element(document, "span", "figure-label", &item.label)?;
    set_style(&label, &label_style(turn))?;
    append(&element, &label)?;
    let mut node = FigureNode {
        element,
        label,
        look: FigureLook::of(item, turn),
        turn,
        shape: item.shape,
        kind: item.kind.clone(),
        label_text: item.label.clone(),
        portrait: None,
        mood: None,
        speaking: false,
        pose_transition: false,
        pose_tick: 0,
        frame,
    };
    sync_portrait(document, &mut node, item)?;
    sync_visual_state(&mut node, item)?;
    Ok(node)
}

/// Forwards server-supplied presentational visual metadata (`data-mood`, `data-speaking`) onto
/// the figure element when changed, skipping DOM writes on unchanged frames.
fn sync_visual_state(node: &mut FigureNode, item: &ElementView) -> Result<(), JsValue> {
    let wanted_mood = figure_mood(item);
    if node.mood.as_deref() != wanted_mood {
        match wanted_mood {
            Some(mood) => {
                node.element.set_attribute("data-mood", mood)?;
                node.mood = Some(mood.to_owned());
            }
            None => {
                node.element.remove_attribute("data-mood")?;
                node.mood = None;
            }
        }
    }
    let wanted_speaking = figure_speaking(item);
    if node.speaking != wanted_speaking {
        if wanted_speaking {
            node.element.set_attribute("data-speaking", "true")?;
        } else {
            node.element.remove_attribute("data-speaking")?;
        }
        node.speaking = wanted_speaking;
    }
    Ok(())
}

/// Draws the figure's portrait, when it has one, as a picture filling the figure. A portrait that
/// is not a picture of a known type is left out, so a figure never shows a broken image. The
/// picture is kept as a known child, so pose swaps update `src` in place without recreating the
/// figure or its image element.
fn sync_portrait(
    document: &Document,
    node: &mut FigureNode,
    item: &ElementView,
) -> Result<(), JsValue> {
    let wanted = item
        .portrait()
        .filter(|name| media_kind(name) == Some(MediaKind::Image));
    match (wanted, &mut node.portrait) {
        (Some(name), Some((image, shown))) => {
            if shown != name {
                image.set_attribute("src", &media_file(name))?;
                image.set_attribute("data-media", name)?;
                name.clone_into(shown);
            }
        }
        (Some(name), None) => {
            let image = element(document, "img", "figure-portrait")?;
            image.set_attribute("src", &media_file(name))?;
            image.set_attribute("data-media", name)?;
            image.set_attribute("alt", &item.label)?;
            append(&node.element, &image)?;
            node.portrait = Some((image, name.to_owned()));
        }
        (None, Some(_)) => {
            if let Some((image, _)) = node.portrait.take() {
                image.remove();
            }
        }
        (None, None) => {}
    }
    Ok(())
}

/// Brings an existing figure up to date without replacing it, so the browser can glide it from
/// where it was to where it is now and swap emotional/talking pose images in place. Only what
/// differs is written.
fn update_figure(
    document: &Document,
    node: &mut FigureNode,
    item: &ElementView,
    frame: u64,
) -> Result<(), JsValue> {
    node.frame = frame;
    let turn = next_turn(node.turn, item.rotation_degrees);
    let next_look = FigureLook::of(item, turn);
    let style_changed = !node.look.matches(item, turn);
    let pose_changed = figure_pose_changed(&node.look, &next_look);
    if style_changed {
        set_style(&node.element, &figure_style(item, turn))?;
        if node.turn != turn {
            set_style(&node.label, &label_style(turn))?;
        }
        node.turn = turn;
    }
    if style_changed || pose_changed {
        node.look = next_look;
    }
    if node.shape != item.shape {
        node.element
            .set_attribute("class", figure_class(item.shape, node.pose_transition))?;
        node.shape = item.shape;
    }
    if node.kind != item.kind {
        node.element
            .set_attribute("title", &format!("{} ({})", item.id, item.kind))?;
        node.kind.clone_from(&item.kind);
    }
    if node.label_text != item.label {
        node.label.set_text_content(Some(&item.label));
        if let Some((image, _)) = &node.portrait {
            image.set_attribute("alt", &item.label)?;
        }
        node.label_text.clone_from(&item.label);
    }
    sync_portrait(document, node, item)?;
    sync_visual_state(node, item)?;
    if pose_changed {
        if node.portrait.is_some() {
            node.pose_tick = node.pose_tick.wrapping_add(1);
            node.element
                .set_attribute("data-pose-tick", &node.pose_tick.to_string())?;
            if !node.pose_transition {
                node.pose_transition = true;
                node.element
                    .set_attribute("class", figure_class(node.shape, true))?;
            }
        } else if node.pose_transition {
            node.pose_transition = false;
            node.element
                .set_attribute("class", figure_class(node.shape, false))?;
            node.element.remove_attribute("data-pose-tick")?;
        }
    }
    Ok(())
}

/// What the page keeps of the shared screen between draws.
pub struct TvHandles {
    /// The layer the camera moves.
    world: Element,
    // TODO(DEV-12): a browser-target test that `top` is the stage's last child, takes the camera's
    // style with `world`, and that the leaving copy freezes both.
    /// The layer of the anchored bubbles. It follows the camera exactly as `world` does, but it is
    /// the last thing on the stage, so a bubble lies over the caption, the party strip and every
    /// other overlay and never under them (they cannot be ordered between the pieces of `world`,
    /// which is one layer for the picture and the bubbles).
    top: Element,
    /// The layer the figures are in.
    layer: Element,
    figures: Figures,
    /// What was last written to the world's style.
    camera_drawn: Option<CameraDrawn>,
    /// The slot of the backdrop, whose picture is the plate the camera zooms into.
    backdrop: Element,
    /// The zoom the plate can bear, worked out for one move and one plate width.
    ceiling: Option<ZoomCeiling>,
    /// The move whose cut zoom was last logged, so it is said once.
    clamp_logged: u64,
    /// The stage, which the anchored bubbles are measured in.
    stage: Element,
    /// Where the anchored bubbles were placed, so they move only when they must.
    bubbles: BubbleLayout,
    /// The `data-faces` value last written to `top`, so unchanged frames skip the DOM write.
    faces_drawn: Option<String>,
    /// The latest scanned plate size, used to refit overlays when `.tv-stage` resizes before load.
    picture_px: Option<(u32, u32)>,
}

/// Records `.tv-stage`'s measured layout box as the live frame for `plate_fit`. Returns true
/// when the recorded dimensions changed.
fn sync_stage_frame(stage: &Element) -> bool {
    let width = f64::from(stage.client_width());
    let height = f64::from(stage.client_height());
    if width <= 0.0 || height <= 0.0 {
        return false;
    }
    let previous = stage_frame_size();
    set_stage_frame_size(width, height);
    previous != (width, height)
}

/// Measures the live `.tv-stage` frame (falling back to the viewport on `/tv` before the stage is
/// attached to the document) and stores it in `plate_fit`.
fn sync_stage_frame_in_document(document: &Document) {
    if let Ok(Some(stage)) = document.query_selector(".tv-stage")
        && stage.client_width() > 0
        && stage.client_height() > 0
    {
        sync_stage_frame(&stage);
        return;
    }
    if let Some(window) = web_sys::window()
        && let Ok(pathname) = window.location().pathname()
        && PageRole::of_path(&pathname) == PageRole::Tv
        && let (Ok(width), Ok(height)) = (window.inner_width(), window.inner_height())
        && let (Some(width), Some(height)) = (width.as_f64(), height.as_f64())
    {
        set_stage_frame_size(width, height);
    }
}

/// A zoom ceiling and what it was worked out from.
#[derive(Clone, Copy)]
struct ZoomCeiling {
    serial: u64,
    plate_px: Option<(u32, u32)>,
    limit: ZoomLimit,
    percent: u16,
}

impl TvHandles {
    /// Makes the figures match `elements` and frames the world for `camera`. `elements` is `None`
    /// while the page does not know the stage yet; the figures are left as they are and the whole
    /// stage shows.
    pub fn sync(
        &mut self,
        document: &Document,
        elements: Option<&[ElementView]>,
        camera: Option<&Camera>,
        layout: Option<&ImageLayout>,
        zoom_limit: ZoomLimit,
    ) -> Result<(), JsValue> {
        self.picture_px = layout
            .map(|layout| (layout.picture().width_px, layout.picture().height_px))
            .filter(|(width, height)| *width > 0 && *height > 0);
        if sync_stage_frame(&self.stage) {
            self.ceiling = None;
        }
        if let Some(elements) = elements {
            self.figures.sync(document, &self.layer, elements)?;
        }
        let ceiling = match camera {
            Some(camera) => self.zoom_ceiling(camera, zoom_limit),
            None => MAXIMUM_ZOOM_PERCENT,
        };
        // The camera can also aim at a character of the backdrop's layout (`region:<label>`): its
        // targets join the stage's elements for the camera only and are never drawn.
        let with_regions;
        let followed = match layout {
            Some(layout) => {
                let mut all = elements.map(<[ElementView]>::to_vec).unwrap_or_default();
                all.extend(region_target_elements(layout));
                with_regions = all;
                Some(with_regions.as_slice())
            }
            None => elements,
        };
        // The faces of the plate's cast, whoever is speaking, for the bubbles and the clue board.
        match layout {
            Some(layout) => {
                let faces = crate::view::roleplay::named_faces(layout);
                if self.faces_drawn.as_deref() != Some(faces.as_str()) {
                    self.top.set_attribute("data-faces", &faces)?;
                    self.faces_drawn = Some(faces);
                }
            }
            None => {
                if self.faces_drawn.as_deref() != Some("") {
                    self.top.set_attribute("data-faces", "")?;
                    self.faces_drawn = Some(String::new());
                }
            }
        }
        let now = now_ms()?;
        let plan =
            with_continuity(|continuity| continuity.camera_plan(now, camera, followed, ceiling));
        self.frame_camera(&plan)
    }

    /// The pixel size of the backdrop's picture, once it has loaded. During a crossfade the slot
    /// holds several pictures: the newest one that has loaded counts, so the camera keeps its
    /// ceiling while the new plate loads.
    fn plate_px(&self) -> Option<(u32, u32)> {
        let layers = self.backdrop.children();
        (0..layers.length())
            .rev()
            .filter_map(|index| layers.item(index))
            .filter_map(|frame| frame.first_element_child())
            .filter_map(|image| image.dyn_into::<HtmlImageElement>().ok())
            .map(|image| (image.natural_width(), image.natural_height()))
            .find(|(width, _)| *width > 0)
    }

    /// The zoom the picture can bear for this move. A request over it is drawn at the ceiling and
    /// noted once on the camera's timeline record, not cut silently. The stage is measured only
    /// when the move or the plate changes, because reading its width makes the browser lay the
    /// page out.
    fn zoom_ceiling(&mut self, camera: &Camera, limit: ZoomLimit) -> u16 {
        let plate = self.plate_px();
        let known = self.ceiling.filter(|known| {
            known.serial == camera.serial && known.plate_px == plate && known.limit == limit
        });
        let percent = match known {
            Some(known) => known.percent,
            None => {
                let ratio = web_sys::window().map_or(1.0, |window| window.device_pixel_ratio());
                // The picture's pixels are spread over the width it is drawn at, which is the
                // stage's only when the picture fills the frame's width.
                let drawn = plate.map_or(1.0, |(width, height)| {
                    f64::from(PlateFit::of_size(width, height).width())
                });
                let stage_px =
                    (f64::from(self.world.client_width()) * ratio * drawn).round() as u32;
                let percent = zoom_ceiling_under(limit, plate.map(|(width, _)| width), stage_px);
                self.ceiling = Some(ZoomCeiling {
                    serial: camera.serial,
                    plate_px: plate,
                    limit,
                    percent,
                });
                percent
            }
        };
        if let (_, Some(allowed)) = clamped_zoom(camera.zoom_percent, percent)
            && self.clamp_logged != camera.serial
        {
            self.clamp_logged = camera.serial;
            let now = crate::page_log::now_ms();
            crate::page_log::with_log(|log| {
                log.note_camera_clamp(camera.serial, camera.zoom_percent, allowed, now)
            });
        }
        percent
    }

    /// Writes the camera's style when it differs from what is there. A move that is under way is
    /// only aimed at its new end, so a target that is travelling is followed without restarting
    /// the move.
    fn frame_camera(&mut self, plan: &CameraPlan) -> Result<(), JsValue> {
        match camera_action(self.camera_drawn.as_ref(), plan) {
            CameraAction::Unchanged => {}
            CameraAction::Retarget => {
                let transform = plan.to.transform();
                for layer in [&self.world, &self.top] {
                    let html = layer
                        .dyn_ref::<HtmlElement>()
                        .ok_or_else(|| JsValue::from_str("a world layer is not an html element"))?;
                    let declarations = html.style();
                    declarations.set_property("--cam-to", &transform)?;
                    declarations.set_property("transform", &transform)?;
                }
            }
            CameraAction::Restyle => {
                // A new move written over a move's finished animation of the same name does not
                // restart it: the picture would cut to the new end. Taking the animation off and
                // reading the layout makes the browser start the new one from its first frame.
                if self.camera_drawn.as_ref().is_some_and(|drawn| drawn.moving) {
                    for layer in [&self.world, &self.top] {
                        let html = layer.dyn_ref::<HtmlElement>().ok_or_else(|| {
                            JsValue::from_str("a world layer is not an html element")
                        })?;
                        html.style().set_property("animation", "none")?;
                        let _ = html.offset_width();
                    }
                }
                let style = camera_style(plan);
                set_style(&self.world, &style)?;
                set_style(&self.top, &style)?;
            }
        }
        self.camera_drawn = Some(CameraDrawn::of(plan));
        if self.bubbles.framing_moved(&plan.to) {
            self.place_bubbles()?;
        }
        Ok(())
    }

    /// Places the anchored bubbles clear of the screen's chrome and of each other, for the camera
    /// as it rests (or will rest, when it is moving). The page calls it when the bubbles, the
    /// stage's layout or the camera's framing changed; a placement that did not change writes
    /// nothing.
    pub fn place_bubbles(&mut self) -> Result<(), JsValue> {
        if sync_stage_frame(&self.stage) {
            self.ceiling = None;
            self.refit_stage_layers()?;
        }
        let framing = self
            .camera_drawn
            .as_ref()
            .map_or(Framing::WHOLE_STAGE, |drawn| drawn.to);
        self.bubbles.place(&self.stage, &framing)
    }

    /// Refits backdrop layers, SAM overlays, and speaker outlines after `.tv-stage` changes size.
    fn refit_stage_layers(&self) -> Result<(), JsValue> {
        let layers = self.backdrop.children();
        for index in 0..layers.length() {
            let Some(layer) = layers.item(index) else {
                continue;
            };
            let size = layer
                .query_selector(".tv-backdrop-image")?
                .and_then(|image| image.dyn_into::<HtmlImageElement>().ok())
                .map(|image| (image.natural_width(), image.natural_height()))
                .filter(|(width, height)| *width > 0 && *height > 0)
                .or(self.picture_px);
            if let Some((width, height)) = size {
                crate::view::plate_fade::fit_backdrop(&layer, PlateFit::of_size(width, height))?;
            }
        }
        let Some((width, height)) = self.plate_px().or(self.picture_px) else {
            return Ok(());
        };
        let fit = PlateFit::of_size(width, height);
        if let Some(sam) = self.world.query_selector(".sam-layer")? {
            set_style(&sam, &fit.box_style())?;
        }
        let (left, top) = fit.stage_fraction((0, 0));
        let (right, bottom) = fit.stage_fraction((1000, 1000));
        let outlines = self.top.query_selector_all(".rp-outline")?;
        for index in 0..outlines.length() {
            let Some(outline) = outlines
                .item(index)
                .and_then(|node| node.dyn_into::<HtmlElement>().ok())
            else {
                continue;
            };
            let style = outline.style();
            style.set_property("left", &format!("{:.3}%", left * 100.0))?;
            style.set_property("top", &format!("{:.3}%", top * 100.0))?;
            style.set_property("width", &format!("{:.3}%", (right - left) * 100.0))?;
            style.set_property("height", &format!("{:.3}%", (bottom - top) * 100.0))?;
        }
        Ok(())
    }
}

/// An empty slot for a piece: it takes no box of its own, so its content lies in the screen as if
/// the slot were not there.
pub fn slot(document: &Document, part: Part) -> Result<Element, JsValue> {
    let slot = element(document, "div", "part")?;
    slot.set_attribute("data-part", part.dom_marker())?;
    Ok(slot)
}

/// The shared screen with its slots empty.
pub struct TvShell {
    pub section: Element,
    pub handles: TvHandles,
    pub slots: Vec<(Part, Element)>,
}

const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";
const AUDIO_UNLOCK_ACTION: &str = "audio:unlock";
const AUDIO_BANNER_TEXT: &str = "Sound muted by browser \u{2014} Click anywhere to enable TV audio";

#[derive(Default)]
struct AudioBannerState {
    element: Option<Element>,
    listeners_armed: bool,
}

thread_local! {
    static AUDIO_BANNER: RefCell<AudioBannerState> = RefCell::new(AudioBannerState::default());
    /// Capture-phase gesture listener active on `window` only while TV audio is autoplay-blocked.
    static AUDIO_UNLOCK_GESTURE: Closure<dyn FnMut(Event)> =
        Closure::<dyn FnMut(Event)>::new(|_: Event| on_audio_unlock_gesture());
}

fn on_audio_unlock_gesture() {
    crate::wake_lock::on_user_gesture();
    let _ = crate::audio::unlock();
}

fn set_unlock_listeners(armed: bool) {
    let Some(window) = web_sys::window() else {
        return;
    };
    AUDIO_UNLOCK_GESTURE.with(|handler| {
        let callback = handler.as_ref().unchecked_ref();
        for event_type in ["pointerdown", "keydown"] {
            let result = if armed {
                window.add_event_listener_with_callback_and_bool(event_type, callback, true)
            } else {
                window.remove_event_listener_with_callback_and_bool(event_type, callback, true)
            };
            if let Err(error) = result {
                crate::audio::note_error(format!(
                    "could not update tv audio unlock listener ({event_type}): {}",
                    js_message(&error)
                ));
            }
        }
    });
}

/// Shows or hides the TV autoplay unlock banner and arms or disarms the window `pointerdown` and
/// `keydown` gesture listeners while audio is waiting for a user click or key press.
pub fn sync_audio_banner(blocked: bool) {
    let (banner, listener_change) = AUDIO_BANNER.with(|state| {
        let mut state = state.borrow_mut();
        let Some(banner) = state.element.clone() else {
            let disarm = std::mem::replace(&mut state.listeners_armed, false);
            return (None, disarm.then_some(false));
        };
        let listener_change = (state.listeners_armed != blocked).then_some(blocked);
        state.listeners_armed = blocked;
        (Some(banner), listener_change)
    });
    if let Some(banner) = banner {
        let result = if blocked {
            banner.remove_attribute("hidden")
        } else {
            banner.set_attribute("hidden", "")
        };
        if let Err(error) = result {
            crate::audio::note_error(format!(
                "could not update tv audio banner visibility: {}",
                js_message(&error)
            ));
        }
    }
    if let Some(armed) = listener_change {
        set_unlock_listeners(armed);
    }
}

fn muted_speaker_icon(document: &Document) -> Result<Element, JsValue> {
    let svg = document.create_element_ns(Some(SVG_NAMESPACE), "svg")?;
    for (name, value) in [
        ("viewBox", "0 0 24 24"),
        ("fill", "none"),
        ("stroke", "currentColor"),
        ("stroke-width", "2"),
        ("stroke-linecap", "round"),
        ("stroke-linejoin", "round"),
        ("aria-hidden", "true"),
        ("focusable", "false"),
        ("class", "tv-audio-banner-icon"),
    ] {
        svg.set_attribute(name, value)?;
    }
    for d in ["M11 5L6 9H2v6h4l5 4V5z", "M22 9l-6 6", "M16 9l6 6"] {
        let path = document.create_element_ns(Some(SVG_NAMESPACE), "path")?;
        path.set_attribute("d", d)?;
        svg.append_child(&path)?;
    }
    Ok(svg)
}

fn audio_unlock_banner(document: &Document) -> Result<Element, JsValue> {
    let banner = kit_button_box(document, "tv-audio-banner", Some(AUDIO_UNLOCK_ACTION))?;
    banner.set_attribute("aria-live", "polite")?;
    append(&banner, &muted_speaker_icon(document)?)?;
    append(
        &banner,
        &text_element(document, "span", "tv-audio-banner-text", AUDIO_BANNER_TEXT)?,
    )?;
    let blocked = crate::audio::is_blocked();
    if !blocked {
        banner.set_attribute("hidden", "")?;
    }
    AUDIO_BANNER.with(|state| {
        state.borrow_mut().element = Some(banner.clone());
    });
    sync_audio_banner(blocked);
    Ok(banner)
}

/// Builds the shared screen's shell: the stage, the world layer with its slots and figure layer,
/// and a slot for each of the other pieces.
pub fn shell(document: &Document) -> Result<TvShell, JsValue> {
    sync_stage_frame_in_document(document);
    let section = element(document, "section", "device device-tv")?;
    section.set_attribute("aria-label", "The shared screen")?;
    let stage = element(document, "div", "tv-stage")?;
    // The camera moves this layer; the place, card, status, caption and party stay on the screen.
    let world = element(document, "div", "tv-world")?;
    // The same camera, lying over the caption and the rest of the screen, for the bubbles.
    let top = element(document, "div", "tv-world-top")?;
    // The top left of the screen is one column, so the place, the scene's title and the clue board
    // lie under one another instead of over each other.
    let heading = element(document, "div", "tv-heading")?;
    let layer = element(document, "div", "tv-figures")?;
    let mut slots = Vec::new();
    let mut backdrop = None;
    for part in PARTS {
        let holder = slot(document, part)?;
        if part == Part::TvBackdrop {
            backdrop = Some(holder.clone());
        }
        let parent = match part {
            Part::TvBackdrop | Part::TvGrid | Part::TvSam => &world,
            Part::TvAnchors => &top,
            Part::TvPlace | Part::TvClues => &heading,
            _ => &stage,
        };
        // The figures come after the backdrop and the grid, and before everything on the screen.
        if part == Part::TvPlace {
            append(&world, &layer)?;
            append(&stage, &world)?;
            append(&stage, &heading)?;
        }
        append(parent, &holder)?;
        slots.push((part, holder));
    }
    append(&stage, &top)?;
    append(&section, &stage)?;
    let audio_banner = audio_unlock_banner(document)?;
    append(&section, &audio_banner)?;
    Ok(TvShell {
        section,
        handles: TvHandles {
            world,
            top,
            layer,
            figures: Figures::default(),
            camera_drawn: None,
            backdrop: backdrop
                .ok_or_else(|| JsValue::from_str("the shared screen has no backdrop slot"))?,
            ceiling: None,
            clamp_logged: 0,
            stage,
            bubbles: BubbleLayout::default(),
            faces_drawn: None,
            picture_px: None,
        },
        slots,
    })
}

fn grid(document: &Document) -> Result<Element, JsValue> {
    element(document, "div", "stage-grid")
}

fn status_banner(document: &Document, status: Status) -> Result<Option<Element>, JsValue> {
    let chip = StatusChip { status };
    if chip.text().is_none() {
        return Ok(None);
    }
    crate::kit::draw::panels(
        document,
        &KitPanels {
            status: Some(chip),
            ..KitPanels::default()
        },
        None,
    )
    .map(Some)
}

fn caption(document: &Document, scene: &TvScene) -> Result<Option<Element>, JsValue> {
    if let Some(narration) = &scene.narration {
        return narration_box(document, narration).map(Some);
    }
    let Some(caption) = &scene.caption else {
        return Ok(None);
    };
    let node = element(document, "div", "tv-caption")?;
    if let Some(speaker) = &caption.speaker {
        append(
            &node,
            &text_element(document, "div", "tv-speaker", speaker)?,
        )?;
    }
    append(
        &node,
        &text_element(document, "div", "tv-line", &caption.text)?,
    )?;
    Ok(Some(node))
}

/// The narrator's box: the kit's (`kit::narration`) in the caption layer, so it keeps the caption's
/// place in the lower third and lies over the outline layer, the camera never moving it. The kit
/// has no dwell note, so there is none.
fn narration_box(document: &Document, narration: &NarrationBox) -> Result<Element, JsValue> {
    let layer = element(
        document,
        "div",
        &format!(
            "tv-caption tv-narration tv-narration-{}",
            narration.placement.key()
        ),
    )?;
    append(
        &layer,
        &crate::kit::draw::panels(
            document,
            &KitPanels {
                narration: Some(Narration::from(narration)),
                ..KitPanels::default()
            },
            None,
        )?,
    )?;
    Ok(layer)
}

fn party(document: &Document, scene: &TvScene) -> Result<Option<Element>, JsValue> {
    crate::view::seats::tv_strip(document, scene)
}

/// What goes in the slot of `part`, or `None` when the piece is empty. A part that is not of the
/// shared screen is an error: the caller asked the wrong view.
pub fn build_part(
    document: &Document,
    part: Part,
    scene: &TvScene,
    controls: &Controls,
    room_code: Option<&str>,
) -> Result<Option<Element>, JsValue> {
    sync_stage_frame_in_document(document);
    match part {
        Part::TvBackdrop => scene
            .backdrop
            .as_ref()
            .map(|image| {
                let layer = picture(document, "tv-backdrop", image)?;
                // A plate with a scan is fitted at once from the scan's picture size; any other
                // when its image has loaded (`plate_fade::on_image`).
                if let Some(layout) = scene.backdrop_layout() {
                    crate::view::plate_fade::fit_backdrop(
                        &layer,
                        PlateFit::of_picture(layout.picture()),
                    )?;
                }
                Ok(layer)
            })
            .transpose(),
        Part::TvGrid => controls.show_grid.then(|| grid(document)).transpose(),
        Part::TvAnchors => {
            sync_cue_speaking_figures(document, scene.roleplay.as_ref());
            crate::view::roleplay::anchored(document, scene)
        }
        Part::TvSam => match scene.backdrop_layout() {
            Some(layout) if controls.show_sam => {
                crate::view::sam::layer(document, layout).map(Some)
            }
            _ => Ok(None),
        },
        Part::TvPlace => crate::view::brand::place(document, scene).map(Some),
        Part::TvCard => scene
            .card
            .as_ref()
            .map(|image| picture(document, "tv-card", image))
            .transpose(),
        Part::TvStoryboard => storyboard_layer(document, scene.storyboard.as_ref()),
        Part::TvPanels => crate::view::overlays::panels(document, scene, room_code),
        Part::TvStatus => status_banner(document, controls.status_for(&scene.status)),
        Part::TvPills => crate::view::pills::build(document, scene, room_code),
        Part::TvCaption => caption(document, scene),
        Part::TvParty => party(document, scene),
        Part::TvClues => crate::view::clues::board(document, scene),
        Part::TvStory => crate::view::story::mark(document, scene),
        Part::TvInventory => crate::view::inventory::panel(document, scene, controls),
        Part::TvRoll => crate::view::roll::card(document, scene),
        Part::TvTitle => title(document, scene),
        Part::TvShownClue => {
            crate::view::clues::shown(document, scene.clues.as_ref(), scene.shown_clue.as_deref())
        }
        Part::TvBattle => battle_overlay(document, scene, controls),
        other => Err(JsValue::from_str(&format!(
            "{} is not a piece of the shared screen",
            other.dom_marker()
        ))),
    }
}

/// Syncs `data-cue-speaking="true"` on staged `.figure` nodes whose `data-id` matches an active
/// non-thought speech bubble in `roleplay`, bringing any speaking character to the front (`BL-23`).
fn sync_cue_speaking_figures(
    document: &Document,
    roleplay: Option<&crate::lobby::model::RoleplayScene>,
) {
    let Ok(nodes) = document.query_selector_all(".tv-figures .figure[data-id]") else {
        return;
    };
    let active: Vec<&str> = roleplay
        .map(|card| {
            card.bubbles
                .iter()
                .filter(|bubble| bubble.tone != crate::lobby::model::BubbleTone::Thought)
                .filter_map(|bubble| bubble.anchor.as_ref().map(|anchor| anchor.region.as_str()))
                .collect()
        })
        .unwrap_or_default();
    for index in 0..nodes.length() {
        let Some(node) = nodes.item(index) else {
            continue;
        };
        let Ok(el) = node.dyn_into::<Element>() else {
            continue;
        };
        let is_speaking = el
            .get_attribute("data-id")
            .is_some_and(|id| active.iter().any(|region| region.eq_ignore_ascii_case(&id)));
        if is_speaking {
            let _ = el.set_attribute("data-cue-speaking", "true");
        } else if el.has_attribute("data-cue-speaking") {
            let _ = el.remove_attribute("data-cue-speaking");
        }
    }
}

/// The chapter title card of `scene` over the whole screen (the kit's renderer), or `None`.
fn title(document: &Document, scene: &TvScene) -> Result<Option<Element>, JsValue> {
    let Some(card) = &scene.title_card else {
        return Ok(None);
    };
    let layer = crate::kit::draw::panels(
        document,
        &KitPanels {
            title_cards: vec![card.clone()],
            ..KitPanels::default()
        },
        None,
    )?;
    layer.set_attribute("class", "kit tv-title")?;
    layer.set_attribute("aria-label", "The chapter")?;
    Ok(Some(layer))
}

/// Optional living storyboard layer (`Part::TvStoryboard`): renders nothing in `FullFrame` mode
/// (zero DOM/layout impact on full-frame display plates), floating PiP beat inset cards docked on
/// the right edge in `CollagePip`, and a 35% right-hand 3-beat vertical storyboard strip in
/// `CollageStrip`.
fn storyboard_layer(
    document: &Document,
    board: Option<&StoryboardBoard>,
) -> Result<Option<Element>, JsValue> {
    let Some(board) = board.filter(|board| board.mode.is_collage()) else {
        return Ok(None);
    };
    let mode_key = board.mode.key();
    let layer = element(
        document,
        "aside",
        &format!("tv-storyboard tv-storyboard-{mode_key}"),
    )?;
    layer.set_attribute("data-mode", mode_key)?;
    layer.set_attribute("aria-label", board.mode.label())?;
    let total = board.insets.len();
    for (index, inset) in board.insets.iter().rev().enumerate() {
        let is_latest = index == 0;
        let card = storyboard_card(document, inset, is_latest, total.saturating_sub(index))?;
        append(&layer, &card)?;
    }
    if board.mode == VisualDisplayMode::CollageStrip && board.insets.is_empty() {
        let placeholder = kit_empty_block(
            document,
            "tv-storyboard-empty",
            None,
            ("span", "tv-storyboard-empty-title", "Living Storyboard"),
            (
                "span",
                "tv-storyboard-empty-hint",
                "Beat insets will appear here as the scene unfolds.",
            ),
        )?;
        append(&layer, &placeholder)?;
    }
    Ok(Some(layer))
}

fn storyboard_card(
    document: &Document,
    inset: &StoryboardInset,
    is_latest: bool,
    ordinal: usize,
) -> Result<Element, JsValue> {
    let class = if is_latest {
        "tv-inset-card tv-inset-latest"
    } else {
        "tv-inset-card"
    };
    let card = kit_card(document, "figure", class, None)?;
    card.set_attribute("data-inset-id", &inset.id.to_string())?;
    card.set_attribute("data-beat-ordinal", &ordinal.to_string())?;
    if let Some(shot) = inset.shot.as_deref() {
        card.set_attribute("data-shot", shot)?;
    }
    let frame = element(document, "div", "tv-inset-frame")?;
    let img = element(document, "img", "tv-inset-image")?;
    img.set_attribute("src", &media_file(&inset.media))?;
    img.set_attribute("data-media", &inset.media)?;
    img.set_attribute("loading", "eager")?;
    img.set_attribute("decoding", "async")?;
    let alt = inset
        .caption
        .as_deref()
        .or(inset.speaker.as_deref())
        .unwrap_or("Scene beat inset");
    img.set_attribute("alt", alt)?;
    append(&frame, &img)?;
    append(&card, &frame)?;
    let speaker = inset
        .speaker
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let caption = inset
        .caption
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if speaker.is_some() || caption.is_some() {
        let bar = element(document, "figcaption", "tv-inset-caption")?;
        if let Some(who) = speaker {
            append(
                &bar,
                &text_element(document, "span", "tv-inset-speaker", who)?,
            )?;
        }
        if let Some(text) = caption {
            append(
                &bar,
                &text_element(document, "span", "tv-inset-text", text)?,
            )?;
        }
        append(&card, &bar)?;
    }
    Ok(card)
}

/// Full-screen 3D tactical battle iframe overlay when the host launches a battle encounter.
fn battle_overlay(
    document: &Document,
    scene: &TvScene,
    controls: &Controls,
) -> Result<Option<Element>, JsValue> {
    let Some(battle) = &scene.active_battle else {
        return Ok(None);
    };
    let Some(mut src) = crate::scene_apply::safe_battle_tv_iframe_src(battle) else {
        return Ok(None);
    };
    src.push_str("&fps=");
    src.push_str(controls.frame_limit.battle_fps_param());
    if controls.maintain_aspect_16_9 {
        src.push_str("&res=");
        src.push_str(controls.stage_resolution.key());
    }
    #[cfg(feature = "studio")]
    src.push_str("&rev=latest");
    let overlay = element(document, "div", "tv-battle-overlay")?;
    overlay.set_attribute("data-battle-level", &battle.level)?;
    let frame = element(document, "iframe", "tv-battle-frame")?;
    frame.set_attribute("src", &src)?;
    frame.set_attribute("title", &battle.title)?;
    frame.set_attribute("allow", "autoplay; fullscreen; screen-wake-lock")?;
    append(&overlay, &frame)?;
    Ok(Some(overlay))
}

/// Logs a failure to move the figures; a draw that cannot finish is shown in the console, not
/// hidden.
pub fn log_sync_failure(error: &JsValue) {
    let message = format!("could not move the figures: {}", js_message(error));
    web_sys::console::error_1(&JsValue::from_str(&message));
    crate::page_log::note_error(crate::timeline::ErrorSource::Stage, &message);
}
