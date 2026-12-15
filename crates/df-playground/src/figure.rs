//! The inline style of a figure on the shared screen: its place, size, layer, colour and turn.
//!
//! It owns what a figure's style says and which way round a turn goes, from numbers and a checked
//! colour only: no id, label or other text of a fixture reaches a style. It never touches the page,
//! so native tests cover it; `view::tv` applies what it returns.

use crate::fixture::{ElementShape, ElementView, PivotView};
use crate::layout::{stage_percent, stage_size_percent};
use crate::limits::MAXIMUM_PIVOT_PERCENT;
use crate::style::css_color;

/// Maximum length of a server-supplied presentational mood token forwarded to `data-mood`.
const MAXIMUM_MOOD_TOKEN_BYTES: usize = 32;

/// A full turn is the same picture as none.
const FULL_TURN_DEGREES: i64 = 360;
const HALF_TURN_DEGREES: i64 = 180;

/// The turn to draw for a figure that is new to the page, with no earlier turn to glide from.
pub fn first_turn(item: &ElementView) -> i64 {
    i64::from(item.rotation_degrees) % FULL_TURN_DEGREES
}

/// The turn to draw when a figure already drawn at `drawn_turn` is now at `rotation_degrees`, so
/// that the browser's glide takes the short way round: from 350 to 10 is 20 degrees on, not 340
/// back. The result differs from `rotation_degrees` by whole turns and keeps growing or shrinking
/// as a figure goes round, because a drawn turn is never wrapped back (that would spin it).
pub fn next_turn(drawn_turn: i64, rotation_degrees: u16) -> i64 {
    let target = i64::from(rotation_degrees) % FULL_TURN_DEGREES;
    let clockwise = (target - drawn_turn).rem_euclid(FULL_TURN_DEGREES);
    let step = if clockwise > HALF_TURN_DEGREES {
        clockwise - FULL_TURN_DEGREES
    } else {
        clockwise
    };
    drawn_turn + step
}

/// Whether the host asked to mirror the figure horizontally (`fields["facing"] == "left"` or
/// `fields["flip_x"] == true`). Purely presentational: never infers facing from gameplay state.
pub fn figure_facing_flipped(item: &ElementView) -> bool {
    if item
        .fields
        .get("facing")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|facing| facing.eq_ignore_ascii_case("left"))
    {
        return true;
    }
    item.fields
        .get("flip_x")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// Sanitised server-supplied mood token from `item.fields["mood"]`, for the presentational
/// `data-mood` CSS hook. Never infers mood from text or filenames; only forwards an explicit
/// ASCII token (`a-z`, `A-Z`, `0-9`, `-`, `_`) from the host.
pub fn figure_mood(item: &ElementView) -> Option<&str> {
    item.fields
        .get("mood")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|token| {
            !token.is_empty()
                && token.len() <= MAXIMUM_MOOD_TOKEN_BYTES
                && token
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        })
}

/// Whether the host marked this figure as currently speaking (`item.fields["speaking"]`), for
/// the presentational `data-speaking` CSS hook.
pub fn figure_speaking(item: &ElementView) -> bool {
    match item.fields.get("speaking") {
        Some(serde_json::Value::Bool(flag)) => *flag,
        Some(serde_json::Value::String(text)) => text.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

/// The inline style of a figure turned `turn_degrees`: its place, size, layer and colour, and a
/// transform that keeps the figure centred on its place and turns it about its pivot. Portrait
/// figures with the default pivot anchor their transform origin at `center bottom` so expression
/// and talking pose swaps stay grounded on the character's foot baseline.
pub fn figure_style(item: &ElementView, turn_degrees: i64) -> String {
    let (left, top) = stage_percent(item.x, item.y);
    let height = match item.shape {
        ElementShape::Circle => item.width_units,
        ElementShape::Rect => item.height_units,
    };
    let (width, height) = stage_size_percent(item.width_units, height);
    // Lower things on the stage draw over higher ones, as they would stand in front.
    let layer = (top * 10.0) as i32;
    let color = item
        .color
        .as_deref()
        .and_then(css_color)
        .map_or_else(String::new, |color| format!("background:{color};"));
    let flip = if figure_facing_flipped(item) {
        " scale(-1,1)"
    } else {
        ""
    };
    let origin = if item.portrait().is_some() && item.pivot == PivotView::default() {
        "center bottom".to_owned()
    } else {
        let pivot_x = item.pivot.x_percent.min(MAXIMUM_PIVOT_PERCENT);
        let pivot_y = item.pivot.y_percent.min(MAXIMUM_PIVOT_PERCENT);
        format!("{pivot_x}% {pivot_y}%")
    };
    format!(
        "left:{left:.2}%;top:{top:.2}%;width:{width:.2}%;height:{height:.2}%;\
         z-index:{layer};{color}transform:translate(-50%,-50%) \
         rotate({turn_degrees}deg){flip};transform-origin:{origin};"
    )
}

/// The turn of a figure's label for a figure turned `figure_turn` degrees: the same turn the other
/// way, so the two cancel and the text stays upright and readable whatever the figure does (O.13
/// rule 6). They cancel while they move together, so the label and the figure carry the same
/// glide in the theme (a test pins that).
pub fn label_turn(figure_turn: i64) -> i64 {
    -figure_turn
}

/// The inline style of a figure's label, turned back by the figure's turn.
pub fn label_style(turn_degrees: i64) -> String {
    format!(
        "transform:translateX(-50%) rotate({}deg);",
        label_turn(turn_degrees)
    )
}

/// What a figure's inline style and pose image were made from, so a frame in which nothing it
/// depends on changed writes nothing: every write of a style makes the browser work out styles
/// again, and a moving scene has a frame every 30 ms.
#[derive(Debug, Clone, PartialEq)]
pub struct FigureLook {
    x_bits: u32,
    y_bits: u32,
    width_bits: u32,
    height_bits: u32,
    shape: ElementShape,
    color: Option<String>,
    pivot: (u8, u8),
    turn: i64,
    facing_flipped: bool,
    portrait: Option<String>,
}

impl FigureLook {
    pub fn of(item: &ElementView, turn: i64) -> Self {
        Self {
            x_bits: item.x.to_bits(),
            y_bits: item.y.to_bits(),
            width_bits: item.width_units.to_bits(),
            height_bits: item.height_units.to_bits(),
            shape: item.shape,
            color: item.color.clone(),
            pivot: (item.pivot.x_percent, item.pivot.y_percent),
            turn,
            facing_flipped: figure_facing_flipped(item),
            portrait: item.portrait().map(ToOwned::to_owned),
        }
    }

    /// Whether `figure_style(item, turn)` would be the style this look was made for.
    pub fn matches(&self, item: &ElementView, turn: i64) -> bool {
        self.turn == turn
            && self.x_bits == item.x.to_bits()
            && self.y_bits == item.y.to_bits()
            && self.width_bits == item.width_units.to_bits()
            && self.height_bits == item.height_units.to_bits()
            && self.shape == item.shape
            && self.color == item.color
            && self.pivot == (item.pivot.x_percent, item.pivot.y_percent)
            && self.facing_flipped == figure_facing_flipped(item)
            && self.portrait.is_some() == item.portrait().is_some()
    }
}

/// Whether a figure's server-supplied pose/expression portrait changed between frames, so
/// `view::tv` can apply a subtle CSS transition hook (`is-pose-transition` / `data-pose-tick`)
/// without recreating the figure or resetting its position, scale, or facing.
pub fn figure_pose_changed(previous: &FigureLook, next: &FigureLook) -> bool {
    previous.portrait != next.portrait
}

#[cfg(test)]
mod tests {
    use super::{
        FigureLook, figure_facing_flipped, figure_mood, figure_pose_changed, figure_speaking,
        figure_style,
    };
    use crate::fixture::{ElementShape, ElementView, PivotView};

    fn storybook_character(portrait: Option<&str>, facing: Option<&str>) -> ElementView {
        let mut fields = serde_json::Map::new();
        if let Some(portrait) = portrait {
            fields.insert(
                "portrait".to_owned(),
                serde_json::Value::String(portrait.to_owned()),
            );
        }
        if let Some(facing) = facing {
            fields.insert(
                "facing".to_owned(),
                serde_json::Value::String(facing.to_owned()),
            );
        }
        ElementView {
            id: "hero-aria".to_owned(),
            kind: "character".to_owned(),
            label: "Aria".to_owned(),
            x: 35.0,
            y: 42.0,
            color: None,
            shape: ElementShape::Rect,
            width_units: 12.0,
            height_units: 20.0,
            fields,
            problem: None,
            travelling: None,
            rotation_degrees: 0,
            pivot: PivotView::default(),
        }
    }

    #[test]
    fn figure_pose_changed_detects_expression_and_talking_transitions_only() {
        let joy = storybook_character(Some("joy-1.png"), None);
        let joy_repeat = storybook_character(Some("joy-1.png"), None);
        let talking = storybook_character(Some("talking-2.png"), None);
        let surprise = storybook_character(Some("surprise-1.png"), None);
        let bare_a = storybook_character(None, None);
        let bare_b = storybook_character(None, None);

        let joy_look = FigureLook::of(&joy, 0);
        let joy_repeat_look = FigureLook::of(&joy_repeat, 0);
        let talking_look = FigureLook::of(&talking, 0);
        let surprise_look = FigureLook::of(&surprise, 0);
        let bare_a_look = FigureLook::of(&bare_a, 0);
        let bare_b_look = FigureLook::of(&bare_b, 0);

        assert!(!figure_pose_changed(&joy_look, &joy_repeat_look));
        assert!(!figure_pose_changed(&bare_a_look, &bare_b_look));
        assert!(figure_pose_changed(&joy_look, &talking_look));
        assert!(figure_pose_changed(&talking_look, &surprise_look));
        assert!(figure_pose_changed(&bare_a_look, &joy_look));
        // Swapping between pose images does not require rewriting the inline geometry style.
        assert!(joy_look.matches(&talking, 0));
        assert!(talking_look.matches(&surprise, 0));
    }

    #[test]
    fn figure_style_preserves_bottom_anchor_and_facing_across_pose_swaps() {
        let joy_left = storybook_character(Some("joy-1.png"), Some("left"));
        let talking_left = storybook_character(Some("talking-2.png"), Some("left"));
        let surprise_right = storybook_character(Some("surprise-1.png"), Some("right"));

        let joy_style = figure_style(&joy_left, 0);
        let talking_style = figure_style(&talking_left, 0);
        let right_style = figure_style(&surprise_right, 0);

        assert_eq!(joy_style, talking_style);
        assert!(
            joy_style.ends_with("transform-origin:center bottom;"),
            "portrait figure anchors to foot baseline: {joy_style}"
        );
        assert!(
            joy_style.contains("rotate(0deg) scale(-1,1);"),
            "left-facing figure mirrors horizontally: {joy_style}"
        );
        assert!(
            right_style.ends_with("transform-origin:center bottom;")
                && !right_style.contains("scale(-1,1)"),
            "right-facing figure keeps bottom anchor without mirror: {right_style}"
        );
        assert!(figure_facing_flipped(&joy_left));
        assert!(!figure_facing_flipped(&surprise_right));
    }

    #[test]
    fn visual_state_helpers_forward_only_safe_server_metadata() {
        let mut item = storybook_character(Some("joy-1.png"), None);
        assert_eq!(figure_mood(&item), None);
        assert!(!figure_speaking(&item));

        item.fields.insert(
            "mood".to_owned(),
            serde_json::Value::String("joyful_2".to_owned()),
        );
        item.fields
            .insert("speaking".to_owned(), serde_json::Value::Bool(true));
        assert_eq!(figure_mood(&item), Some("joyful_2"));
        assert!(figure_speaking(&item));

        item.fields.insert(
            "mood".to_owned(),
            serde_json::Value::String("bad\"mood<script>".to_owned()),
        );
        item.fields.insert(
            "speaking".to_owned(),
            serde_json::Value::String("false".to_owned()),
        );
        assert_eq!(figure_mood(&item), None);
        assert!(!figure_speaking(&item));
    }
}
