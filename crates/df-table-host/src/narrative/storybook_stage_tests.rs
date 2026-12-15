//! Unit tests for deterministic Storybook Stage composition and expression pose resolution
//! (Phase 4B).

use df_playground::figure::{figure_facing_flipped, figure_mood, figure_speaking};
use df_playground::fixture::{ElementShape, ElementView, PivotView};
use serde_json::Value;

use super::storybook_stage::{
    HERO_STAGE_MAX_X, HERO_STAGE_MIN_X, LISTENER_STAGE_SCALE, NPC_STAGE_MAX_X, NPC_STAGE_MIN_X,
    SINGLE_ACTOR_CENTER_X, SPEAKER_STAGE_SCALE, StageSide, StagedActorInput, StagedFigurePlacement,
    resolve_actor_pose_from_manifest, resolve_storybook_stage,
};
use crate::creation::expressions::{
    EXPRESSION_TALKING_KEY, ExpressionManifest, ExpressionSetStatus,
    expression_frame_relative_path, hero_actor_key, save_expression_manifest,
};

fn mark_ready(manifest: &mut ExpressionManifest, key: &str) {
    let actor_key = manifest.actor_key.clone();
    let frames = (1..=3)
        .map(|frame_num| expression_frame_relative_path(&actor_key, key, frame_num))
        .collect();
    if let Some(entry) = manifest.sets.get_mut(key) {
        entry.status = ExpressionSetStatus::Ready;
        entry.frames = frames;
    }
    manifest.recompute_completion();
}

fn actor_input(
    actor_key: &str,
    display_name: &str,
    dominant_emotion: &str,
    speaking: bool,
    speech_beat: usize,
    fallback_picture: Option<&str>,
    is_party_hero: bool,
) -> StagedActorInput {
    StagedActorInput {
        actor_key: actor_key.to_owned(),
        display_name: display_name.to_owned(),
        dominant_emotion: dominant_emotion.to_owned(),
        speaking,
        speech_beat,
        fallback_picture: fallback_picture.map(ToOwned::to_owned),
        is_party_hero,
    }
}

fn element_view_from_placement(placement: &StagedFigurePlacement) -> ElementView {
    let mut fields = serde_json::Map::new();
    for (key, value) in placement.fields_map() {
        fields.insert(key, value);
    }
    if let Some(picture) = &placement.picture {
        fields.insert("portrait".to_owned(), Value::String(picture.clone()));
    }
    ElementView {
        id: placement.actor_key.clone(),
        kind: "character".to_owned(),
        label: placement.display_name.clone(),
        x: placement.x_percent,
        y: placement.y_percent,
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
fn stage_side_facing_keys_match_storybook_two_shot_convention() {
    assert_eq!(StageSide::Left.facing_key(), "right");
    assert_eq!(StageSide::Center.facing_key(), "right");
    assert_eq!(StageSide::Right.facing_key(), "left");
}

#[test]
fn speaking_actor_cycles_talking_frames_and_snaps_back_to_dominant_emotion() {
    let key = hero_actor_key(1);
    let mut manifest = ExpressionManifest::pending(&key, "rev-1");
    mark_ready(&mut manifest, EXPRESSION_TALKING_KEY);
    mark_ready(&mut manifest, "fear");

    let expected_talking = [
        "expressions/hero-1/talking-1.png",
        "expressions/hero-1/talking-2.png",
        "expressions/hero-1/talking-3.png",
        "expressions/hero-1/talking-1.png",
    ];
    for (beat, expected) in expected_talking.iter().enumerate() {
        let actor = actor_input(&key, "Aria", "fear", true, beat, Some("ready-1.png"), true);
        let pose = resolve_actor_pose_from_manifest(Some(&manifest), &actor);
        assert_eq!(
            pose.as_deref(),
            Some(*expected),
            "speech_beat={beat} should select {expected}"
        );
    }

    // When speaking finishes, the actor snaps back to their current dominant emotion pose.
    let silent = actor_input(&key, "Aria", "fear", false, 0, Some("ready-1.png"), true);
    assert_eq!(
        resolve_actor_pose_from_manifest(Some(&manifest), &silent).as_deref(),
        Some("expressions/hero-1/fear-1.png")
    );
}

#[test]
fn tier2_emotion_falls_back_to_tier1_when_pending_and_to_fallback_picture_without_manifest() {
    let key = "npc-innkeeper";
    let mut manifest = ExpressionManifest::pending(key, "rev-npc");
    mark_ready(&mut manifest, "joy");

    // "pride" is a Tier-2 set still Pending; fallback_mood_key("pride") maps to ready Tier-1 "joy".
    let proud_npc = actor_input(
        key,
        "Maren",
        "pride",
        false,
        0,
        Some("portrait-maren.png"),
        false,
    );
    assert_eq!(
        resolve_actor_pose_from_manifest(Some(&manifest), &proud_npc).as_deref(),
        Some("expressions/npc-innkeeper/joy-1.png")
    );

    // Once Tier-2 "pride" finishes generating, it takes precedence over Tier-1 fallback.
    mark_ready(&mut manifest, "pride");
    assert_eq!(
        resolve_actor_pose_from_manifest(Some(&manifest), &proud_npc).as_deref(),
        Some("expressions/npc-innkeeper/pride-1.png")
    );

    // Without any manifest on disk/in memory, fall back cleanly to fallback_picture.
    assert_eq!(
        resolve_actor_pose_from_manifest(None, &proud_npc).as_deref(),
        Some("portrait-maren.png")
    );

    // Empty/whitespace fallback pictures resolve to None instead of an empty string.
    let blank_fallback = actor_input(key, "Maren", "pride", false, 0, Some("   "), false);
    assert_eq!(
        resolve_actor_pose_from_manifest(None, &blank_fallback),
        None
    );
}

#[test]
fn heroes_stage_left_npcs_stage_right_with_speaker_foreground_and_playground_fields() {
    let dir = tempfile::tempdir().expect("tempdir");
    let hero_key = hero_actor_key(7);
    let mut hero_manifest = ExpressionManifest::pending(&hero_key, "rev-h7");
    mark_ready(&mut hero_manifest, "joy");
    save_expression_manifest(dir.path(), &hero_manifest).expect("save hero manifest");

    let npc_key = "npc-warden";
    let mut npc_manifest = ExpressionManifest::pending(npc_key, "rev-npc");
    mark_ready(&mut npc_manifest, EXPRESSION_TALKING_KEY);
    mark_ready(&mut npc_manifest, "irritation");
    save_expression_manifest(dir.path(), &npc_manifest).expect("save npc manifest");

    let actors = vec![
        actor_input(
            &hero_key,
            "Kael",
            "Joy",
            false,
            0,
            Some("ready-7.png"),
            true,
        ),
        actor_input(
            "hero-8",
            "Lyra",
            "surprise",
            false,
            0,
            Some("ready-8.png"),
            true,
        ),
        actor_input(
            npc_key,
            "Warden Bram",
            "irritation",
            true,
            1,
            Some("portrait-bram.png"),
            false,
        ),
    ];

    let plan = resolve_storybook_stage(dir.path(), "lantern_gate", "approach", &actors);
    assert_eq!(plan.location_id, "lantern_gate");
    assert_eq!(plan.pov_id, "approach");
    assert_eq!(plan.figures.len(), 3);

    let kael = &plan.figures[0];
    let lyra = &plan.figures[1];
    let bram = &plan.figures[2];

    // Party heroes stage on the left (18%..=42%) facing "right".
    assert_eq!(kael.facing, "right");
    assert_eq!(lyra.facing, "right");
    assert!((kael.x_percent - HERO_STAGE_MIN_X).abs() < f32::EPSILON);
    assert!((lyra.x_percent - HERO_STAGE_MAX_X).abs() < f32::EPSILON);
    assert_eq!(
        kael.picture.as_deref(),
        Some("expressions/hero-7/joy-1.png")
    );
    assert_eq!(lyra.picture.as_deref(), Some("ready-8.png"));

    // NPC stages on the right (58%..=82%, centered at 70% for 1 NPC) facing "left".
    assert_eq!(bram.facing, "left");
    let expected_npc_x = f32::midpoint(NPC_STAGE_MIN_X, NPC_STAGE_MAX_X);
    assert!((bram.x_percent - expected_npc_x).abs() < f32::EPSILON);
    assert_eq!(
        bram.picture.as_deref(),
        Some("expressions/npc-warden/talking-2.png")
    );

    // Active speaker gets foreground scale and higher z_index than listeners.
    assert!((bram.scale - SPEAKER_STAGE_SCALE).abs() < f32::EPSILON);
    assert!((kael.scale - LISTENER_STAGE_SCALE).abs() < f32::EPSILON);
    assert!((lyra.scale - LISTENER_STAGE_SCALE).abs() < f32::EPSILON);
    assert!(bram.z_index > kael.z_index);
    assert!(bram.z_index > lyra.z_index);

    // Verify fields_map() emits exact keys expected by df-playground/src/figure.rs.
    let bram_fields = bram.fields_map();
    assert_eq!(bram_fields.len(), 3);
    assert_eq!(
        bram_fields.get("mood"),
        Some(&Value::String("irritation".to_owned()))
    );
    assert_eq!(bram_fields.get("speaking"), Some(&Value::Bool(true)));
    assert_eq!(
        bram_fields.get("facing"),
        Some(&Value::String("left".to_owned()))
    );

    let kael_view = element_view_from_placement(kael);
    let bram_view = element_view_from_placement(bram);
    assert!(!figure_facing_flipped(&kael_view));
    assert_eq!(figure_mood(&kael_view), Some("joy"));
    assert!(!figure_speaking(&kael_view));

    assert!(figure_facing_flipped(&bram_view));
    assert_eq!(figure_mood(&bram_view), Some("irritation"));
    assert!(figure_speaking(&bram_view));
}

#[test]
fn single_actor_centers_at_fifty_percent_and_empty_cast_returns_empty_plan() {
    let dir = tempfile::tempdir().expect("tempdir");

    let empty = resolve_storybook_stage(dir.path(), "courtyard", "establishing", &[]);
    assert!(empty.figures.is_empty());

    let solo = vec![actor_input(
        "npc-guide",
        "Vesper",
        "trust",
        true,
        0,
        Some("portrait-vesper.png"),
        false,
    )];
    let plan = resolve_storybook_stage(dir.path(), "courtyard", "focal", &solo);
    assert_eq!(plan.figures.len(), 1);
    assert!((plan.figures[0].x_percent - SINGLE_ACTOR_CENTER_X).abs() < f32::EPSILON);
    assert_eq!(plan.figures[0].facing, "right");
    assert_eq!(
        plan.figures[0].picture.as_deref(),
        Some("portrait-vesper.png")
    );
}
