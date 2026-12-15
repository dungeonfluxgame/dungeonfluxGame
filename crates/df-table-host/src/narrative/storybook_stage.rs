//! Deterministic Storybook Stage composition & expression pose resolver (Phase 4B).
//!
//! Resolves each staged actor's active full-body pose from their persisted [`ExpressionManifest`]
//! (cycling `"talking"` frames across `speech_beat` while speaking, otherwise selecting the
//! server-authoritative `dominant_emotion` with Tier-2 -> Tier-1 fallback, and finally falling
//! back to `fallback_picture`) and computes balanced storybook two-shot / ensemble screen slots
//! with facing, foreground speaker emphasis, and presentational `fields` matching
//! `df-playground/src/figure.rs`.
//!
//! Pure server-side stage composition: never performs string/keyword gameplay decisions and never
//! panics on external or incomplete inputs.

#![allow(
    dead_code,
    reason = "Phase 4B storybook stage resolver for stage-sync and tests"
)]

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use crate::creation::expressions::{ExpressionManifest, load_expression_manifest};

/// Horizontal left-side stage band for party heroes (`18%..=42%`).
pub(crate) const HERO_STAGE_MIN_X: f32 = 18.0;
pub(crate) const HERO_STAGE_MAX_X: f32 = 42.0;

/// Horizontal right-side stage band for NPCs (`58%..=82%`).
pub(crate) const NPC_STAGE_MIN_X: f32 = 58.0;
pub(crate) const NPC_STAGE_MAX_X: f32 = 82.0;

/// Horizontal center slot when only a single actor is staged.
pub(crate) const SINGLE_ACTOR_CENTER_X: f32 = 50.0;

/// Grounded vertical baselines (`y_percent`) for listeners and active speakers.
pub(crate) const LISTENER_STAGE_Y: f32 = 82.0;
pub(crate) const SPEAKER_STAGE_Y: f32 = 84.0;

/// Subtle scale emphasis separating the active TTS speaker from listening figures.
pub(crate) const SPEAKER_STAGE_SCALE: f32 = 1.06;
pub(crate) const LISTENER_STAGE_SCALE: f32 = 0.96;

/// Base z-index bands guaranteeing active speakers always render in front of listeners.
pub(crate) const LISTENER_BASE_Z_INDEX: u16 = 10;
pub(crate) const SPEAKER_BASE_Z_INDEX: u16 = 50;
const MAX_Z_INDEX_OFFSET: u16 = 30;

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

/// Server-authoritative per-actor input to [`resolve_storybook_stage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StagedActorInput {
    pub(crate) actor_key: String,
    pub(crate) display_name: String,
    pub(crate) dominant_emotion: String,
    pub(crate) speaking: bool,
    pub(crate) speech_beat: usize,
    pub(crate) fallback_picture: Option<String>,
    pub(crate) is_party_hero: bool,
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
    pub(crate) z_index: u16,
}

impl StagedFigurePlacement {
    /// Emits the presentational `fields` map (`"mood"`, `"speaking"`, `"facing"`) consumed by
    /// `df-playground/src/figure.rs` (`figure_mood`, `figure_speaking`, `figure_facing_flipped`).
    #[must_use]
    pub(crate) fn fields_map(&self) -> BTreeMap<String, Value> {
        let mut fields = BTreeMap::new();
        fields.insert("facing".to_owned(), Value::String(self.facing.to_owned()));
        fields.insert("mood".to_owned(), Value::String(self.mood.clone()));
        fields.insert("speaking".to_owned(), Value::Bool(self.speaking));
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

/// Pure helper resolving one actor's pose frame from an optional in-memory [`ExpressionManifest`],
/// falling back cleanly to `actor.fallback_picture` when no ready pose is available.
#[must_use]
pub(crate) fn resolve_actor_pose_from_manifest(
    manifest: Option<&ExpressionManifest>,
    actor: &StagedActorInput,
) -> Option<String> {
    if let Some(frame) = manifest.and_then(|entry| {
        entry.resolve_pose(&actor.dominant_emotion, actor.speaking, actor.speech_beat)
    }) {
        return Some(frame.to_owned());
    }
    actor
        .fallback_picture
        .as_deref()
        .map(str::trim)
        .filter(|picture| !picture.is_empty())
        .map(ToOwned::to_owned)
}

/// Deterministically resolves poses and balanced storybook screen placements for all staged actors
/// at `(location_id, pov_id)`, loading each actor's [`ExpressionManifest`] from `players_dir`.
#[must_use]
pub(crate) fn resolve_storybook_stage(
    players_dir: &Path,
    location_id: &str,
    pov_id: &str,
    actors: &[StagedActorInput],
) -> StorybookStagePlan {
    let hero_count = actors.iter().filter(|actor| actor.is_party_hero).count();
    let npc_count = actors.len().saturating_sub(hero_count);
    let single_actor = actors.len() == 1;

    let mut hero_slot = 0_usize;
    let mut npc_slot = 0_usize;
    let mut figures = Vec::with_capacity(actors.len());

    for (order_idx, actor) in actors.iter().enumerate() {
        let manifest = load_expression_manifest(players_dir, &actor.actor_key);
        let picture = resolve_actor_pose_from_manifest(manifest.as_ref(), actor);

        let (side, x_percent) = if single_actor {
            (StageSide::Center, SINGLE_ACTOR_CENTER_X)
        } else if actor.is_party_hero {
            let x = distribute_slot(hero_slot, hero_count, HERO_STAGE_MIN_X, HERO_STAGE_MAX_X);
            hero_slot = hero_slot.saturating_add(1);
            (StageSide::Left, x)
        } else {
            let x = distribute_slot(npc_slot, npc_count, NPC_STAGE_MIN_X, NPC_STAGE_MAX_X);
            npc_slot = npc_slot.saturating_add(1);
            (StageSide::Right, x)
        };

        let (y_percent, scale, base_z) = if actor.speaking {
            (SPEAKER_STAGE_Y, SPEAKER_STAGE_SCALE, SPEAKER_BASE_Z_INDEX)
        } else {
            (
                LISTENER_STAGE_Y,
                LISTENER_STAGE_SCALE,
                LISTENER_BASE_Z_INDEX,
            )
        };
        let z_offset = u16::try_from(order_idx)
            .unwrap_or(MAX_Z_INDEX_OFFSET)
            .min(MAX_Z_INDEX_OFFSET);
        let z_index = base_z.saturating_add(z_offset);

        figures.push(StagedFigurePlacement {
            actor_key: actor.actor_key.clone(),
            display_name: actor.display_name.clone(),
            picture,
            mood: actor.dominant_emotion.trim().to_ascii_lowercase(),
            speaking: actor.speaking,
            facing: side.facing_key(),
            x_percent,
            y_percent,
            scale,
            z_index,
        });
    }

    StorybookStagePlan {
        location_id: location_id.to_owned(),
        pov_id: pov_id.to_owned(),
        figures,
    }
}

/// Evenly distributes `slot_index` across `[min_x, max_x]`, centering a single member at the
/// midpoint of the band.
#[must_use]
fn distribute_slot(slot_index: usize, count: usize, min_x: f32, max_x: f32) -> f32 {
    if count <= 1 {
        return f32::midpoint(min_x, max_x);
    }
    let last_slot = count.saturating_sub(1);
    let clamped_index = slot_index.min(last_slot);
    let numerator = f32::from(u16::try_from(clamped_index).unwrap_or(u16::MAX));
    let denominator = f32::from(u16::try_from(last_slot).unwrap_or(u16::MAX));
    min_x + (max_x - min_x) * (numerator / denominator)
}
