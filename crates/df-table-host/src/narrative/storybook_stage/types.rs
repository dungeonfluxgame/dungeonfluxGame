//! Core types, constants, coordinate math, and actor-key/scale helpers for the Storybook Stage.

use std::collections::BTreeMap;

use df_table::element::{CANVAS_HEIGHT_UNITS, CANVAS_WIDTH_UNITS, ElementId, Position};
use serde_json::Value;

/// Prefix shared by every storybook stage figure element placed on the live [`Canvas`].
pub(crate) const STORYBOOK_ELEMENT_PREFIX: &str = "sb_";

const MAX_STORYBOOK_ELEMENT_ID_LEN: usize = 128;

/// Horizontal left-side stage band for party heroes (`18%..=42%`).
pub(crate) const HERO_STAGE_MIN_X: f32 = 18.0;
pub(crate) const HERO_STAGE_MAX_X: f32 = 42.0;

/// Horizontal right-side stage band for NPCs (`58%..=82%`).
pub(crate) const NPC_STAGE_MIN_X: f32 = 58.0;
pub(crate) const NPC_STAGE_MAX_X: f32 = 82.0;

/// Horizontal center slot when only a single actor is staged.
pub(crate) const SINGLE_ACTOR_CENTER_X: f32 = 50.0;

/// Grounded vertical baselines (`y_percent`) for listeners and active speakers, leaving clean
/// bottom viewport margin so nameplates sit below character feet without clipping (`V-ART01`).
pub(crate) const LISTENER_STAGE_Y: f32 = 79.0;
pub(crate) const SPEAKER_STAGE_Y: f32 = 80.0;

/// Subtle scale emphasis separating the active TTS speaker from listening figures.
pub(crate) const SPEAKER_STAGE_SCALE: f32 = 1.06;
pub(crate) const LISTENER_STAGE_SCALE: f32 = 0.96;

/// Base z-index bands guaranteeing active speakers always render in front of listeners.
pub(crate) const LISTENER_BASE_Z_INDEX: u16 = 10;
pub(crate) const SPEAKER_BASE_Z_INDEX: u16 = 50;

/// Model tag identifying synthetic SAM-style silhouette layouts derived from staged storybook
/// cutout figures (so newly rendered composition plates preserve them when replacing the backdrop).
pub(crate) const STORYBOOK_SAM_MODEL: &str = "storybook-sam";

/// Horizontal staging side determining which direction a storybook figure faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StageSide {
    Left,
    Center,
    Right,
}

impl StageSide {
    /// Returns the presentational `"facing"` field value expected by `df-playground/src/figure.rs`.
    /// Left- and center-staged figures face `"right"`; right-staged figures face `"left"`.
    #[must_use]
    pub(crate) const fn facing_key(&self) -> &'static str {
        match self {
            Self::Left | Self::Center => "right",
            Self::Right => "left",
        }
    }
}

/// Server-authoritative per-actor input to [`super::resolve_storybook_stage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StagedActorInput {
    pub(crate) actor_key: String,
    pub(crate) display_name: String,
    pub(crate) dominant_emotion: String,
    pub(crate) speaking: bool,
    pub(crate) speech_beat: usize,
    pub(crate) fallback_picture: Option<String>,
    pub(crate) is_party_hero: bool,
    pub(crate) layer: String,
    pub(crate) damage_state: String,
    /// Relative character height scale percentage (`50..=120`, where a 6'0" Medium humanoid is
    /// `100`, a 3'5" Gnome is `64`, and a 7'0" Goliath is `108`).
    pub(crate) scale_pct: u16,
    /// Optional subtle persistent nameplate label identifying which player controls this hero.
    pub(crate) player_label: Option<String>,
}

/// Resolved presentational placement and pose for a single actor on the storybook stage.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StagedFigurePlacement {
    pub(crate) actor_key: String,
    pub(crate) display_name: String,
    pub(crate) picture: Option<String>,
    pub(crate) mood: String,
    pub(crate) speaking: bool,
    pub(crate) facing: &'static str,
    pub(crate) x_percent: f32,
    pub(crate) y_percent: f32,
    pub(crate) scale: f32,
    pub(crate) scale_pct: u16,
    pub(crate) z_index: u16,
    pub(crate) layer: String,
    pub(crate) player_label: Option<String>,
    pub(crate) disguised: bool,
}

impl StagedFigurePlacement {
    /// Emits the presentational `fields` map (`"mood"`, `"speaking"`, `"facing"`, `"scale"`,
    /// `"height_pct"`, `"disguised"`, and optional `"player_label"`) consumed by
    /// `df-playground/src/figure.rs` and the live TV stage.
    #[must_use]
    pub(crate) fn fields_map(&self) -> BTreeMap<String, Value> {
        let mut fields = BTreeMap::new();
        fields.insert("facing".to_owned(), Value::String(self.facing.to_owned()));
        fields.insert("mood".to_owned(), Value::String(self.mood.clone()));
        fields.insert("speaking".to_owned(), Value::Bool(self.speaking));
        fields.insert("scale".to_owned(), Value::from(self.scale_pct));
        fields.insert("height_pct".to_owned(), Value::from(self.scale_pct));
        fields.insert("disguised".to_owned(), Value::Bool(self.disguised));
        if let Some(label) = self
            .player_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            fields.insert("player_label".to_owned(), Value::String(label.to_owned()));
        }
        fields
    }
}

/// Complete deterministic storybook stage layout for a location and camera POV.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StorybookStagePlan {
    pub(crate) location_id: String,
    pub(crate) pov_id: String,
    pub(crate) figures: Vec<StagedFigurePlacement>,
}

/// Computes a character's relative height scale percentage (`55..=115`, where a 6'0" / 72 in
/// Medium humanoid is `100`) from optional `look.values.height` (inches) and `species`.
#[must_use]
pub(crate) fn compute_character_scale_pct(species: &str, height_inches: Option<u32>) -> u16 {
    if let Some(inches) = height_inches.filter(|&h| (24..=120).contains(&h)) {
        return match inches {
            0..=35 => 58,
            36..=46 => {
                // Small species (3'0"–3'10", e.g. 3'5" / 41 in Gnome -> 66%, 3'0" -> 62%, 3'10" -> 70%).
                let pct = 62 + ((inches - 36) * 8 + 5) / 10;
                pct.clamp(62, 70) as u16
            }
            47..=65 => {
                // Short-to-medium (e.g. Dwarf 4'4"–4'10" -> 76%–86%).
                let pct = 71 + ((inches - 47) * 28 + 9) / 18;
                pct.clamp(71, 99) as u16
            }
            66..=74 => 100,
            75..=96 => {
                // Tall / Large-framed (e.g. 7'0" / 84 in Goliath -> 108%).
                let pct = 101 + ((inches - 75) * 11 + 10) / 21;
                pct.clamp(101, 112) as u16
            }
            _ => 115,
        };
    }

    match species.trim().to_ascii_lowercase().as_str() {
        "gnome" | "halfling" | "kobold" | "goblin" | "fairy" => 64,
        "dwarf" => 80,
        "goliath" | "firbolg" | "bugbear" | "minotaur" | "centaur" => 108,
        "dragonborn" | "orc" | "half-orc" => 104,
        _ => 100,
    }
}

#[must_use]
pub(super) fn normalize_scale_pct(raw: u16) -> u16 {
    if raw == 0 { 100 } else { raw.clamp(50, 120) }
}

#[must_use]
pub(super) fn normalize_facing(facing: &str) -> &'static str {
    if facing.trim().eq_ignore_ascii_case("left") {
        "left"
    } else {
        "right"
    }
}

#[must_use]
pub(super) fn normalize_stage_layer(layer: &str) -> String {
    if layer.eq_ignore_ascii_case("background") {
        "background".to_owned()
    } else {
        "foreground".to_owned()
    }
}

#[must_use]
pub(super) fn clamp_stage_percent(raw: f32, fallback: f32) -> f32 {
    if raw.is_finite() {
        raw.clamp(0.0, 100.0)
    } else {
        fallback
    }
}

#[must_use]
pub(super) fn resolve_figure_scale(raw_scale: f32, speaking: bool, scale_pct: u16) -> f32 {
    let base_scale = if raw_scale.is_finite() && raw_scale > 0.0 {
        raw_scale
    } else if speaking {
        SPEAKER_STAGE_SCALE
    } else {
        LISTENER_STAGE_SCALE
    };
    base_scale * (f32::from(scale_pct) / 100.0)
}

/// Converts a stage `(x_percent, y_percent)` pair (`0.0..=100.0`) into canvas units bounded on the
/// live `100.0 x 56.25` canvas (`CANVAS_WIDTH_UNITS x CANVAS_HEIGHT_UNITS`).
#[must_use]
pub(crate) fn stage_percent_to_canvas_position(x_percent: f32, y_percent: f32) -> Position {
    let x_pct = clamp_stage_percent(x_percent, SINGLE_ACTOR_CENTER_X);
    let y_pct = clamp_stage_percent(y_percent, LISTENER_STAGE_Y);
    Position::new(
        (x_pct / 100.0) * CANVAS_WIDTH_UNITS,
        (y_pct / 100.0) * CANVAS_HEIGHT_UNITS,
    )
}

/// Builds a valid, deterministic `sb_*` [`ElementId`] for `actor_key`.
#[must_use]
pub(crate) fn storybook_element_id(actor_key: &str) -> Option<ElementId> {
    let mut sanitized = String::with_capacity(
        STORYBOOK_ELEMENT_PREFIX
            .len()
            .saturating_add(actor_key.len())
            .min(MAX_STORYBOOK_ELEMENT_ID_LEN),
    );
    sanitized.push_str(STORYBOOK_ELEMENT_PREFIX);
    for ch in actor_key.trim().chars() {
        if sanitized.len() >= MAX_STORYBOOK_ELEMENT_ID_LEN {
            break;
        }
        let lower = ch.to_ascii_lowercase();
        if matches!(lower, 'a'..='z' | '0'..='9' | '_' | '-') {
            sanitized.push(lower);
        } else {
            sanitized.push('_');
        }
    }
    if sanitized.len() == STORYBOOK_ELEMENT_PREFIX.len() {
        sanitized.push_str("actor");
    }
    ElementId::new(&sanitized).ok()
}

#[must_use]
pub(crate) fn npc_actor_key(npc_name: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in npc_name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "npc-unknown".to_owned()
    } else {
        format!("npc-{slug}")
    }
}
