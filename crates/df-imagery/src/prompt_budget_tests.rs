use crate::prompt_budget::{
    CAST_MANIFEST_CEILING_CHARS, MAXIMUM_SCENE_PROMPT_CHARS, PromptBudgetConfig,
    ROOM_GEOMETRY_CEILING_CHARS, ScenePromptSections, compose_scene_prompt,
    per_character_budget_chars, truncate_at_word_boundary,
};

#[test]
fn compose_scene_prompt_never_overflows_and_preserves_all_six_sections_under_max_load() {
    let sections = ScenePromptSections {
        camera_style: "35mm Kodak Vision3 500T film still, medium wide lens. ".repeat(15),
        action_staging: "Action: six heroes enter the crowded flour-dusted bakery. ".repeat(20),
        cast_manifest: "Cast (exact count: 10 people): [sheet top-1] auburn ranger; ".repeat(40),
        room_geometry: "Stone hearth at back wall, oak counter center, rain at window. ".repeat(30),
        state_changes: "Shattered lantern glass near threshold, spilled flour on boards. "
            .repeat(12),
        house_closing: "Unreadable hand-inked signs, live-action 35mm photography, PG-13. "
            .repeat(12),
    };

    let result = compose_scene_prompt(&sections, &PromptBudgetConfig::default());
    assert!(
        result.total_chars <= MAXIMUM_SCENE_PROMPT_CHARS,
        "got {} chars",
        result.total_chars
    );
    assert_eq!(result.text.chars().count(), result.total_chars);
    assert!(result.allocations.camera_style_chars > 0);
    assert!(result.allocations.action_staging_chars > 0);
    assert!(result.allocations.cast_manifest_chars >= 1_150);
    assert!(result.allocations.room_geometry_chars >= 640);
    assert!(result.allocations.state_changes_chars >= 240);
    assert!(result.allocations.house_closing_chars >= 340);
}

#[test]
fn compose_scene_prompt_redistributes_unused_slack_deterministically_by_priority() {
    let sections = ScenePromptSections {
        camera_style: "35mm live-action still.".to_owned(),
        action_staging: "Action: the party faces the baker.".to_owned(),
        cast_manifest: "hero line ".repeat(200),
        room_geometry: "room detail ".repeat(150),
        state_changes: String::new(),
        house_closing: "Single continuous cinematic frame, never a grid.".to_owned(),
    };

    let first = compose_scene_prompt(&sections, &PromptBudgetConfig::default());
    let second = compose_scene_prompt(&sections, &PromptBudgetConfig::default());
    assert_eq!(first, second);
    assert!(first.total_chars <= MAXIMUM_SCENE_PROMPT_CHARS);
    // Unused slack from short camera/action/empty state_changes flows to cast_manifest up to
    // its 1,500 ceiling and room_geometry up to its 900 ceiling.
    assert!(first.allocations.cast_manifest_chars > 1_200);
    assert!(first.allocations.cast_manifest_chars <= CAST_MANIFEST_CEILING_CHARS);
    assert!(first.allocations.room_geometry_chars > 660);
    assert!(first.allocations.room_geometry_chars <= ROOM_GEOMETRY_CEILING_CHARS);
}

#[test]
fn truncate_at_word_boundary_respects_words_punctuation_and_utf8() {
    assert_eq!(
        truncate_at_word_boundary("auburn braid, worn green wool cloak, leather quiver", 26),
        "auburn braid, worn green"
    );
    assert_eq!(truncate_at_word_boundary("short text", 50), "short text");
    assert_eq!(truncate_at_word_boundary("anything", 0), "");
    // Multi-byte UTF-8 em-dash and accented letters never panic.
    let utf8 = "élan — battered mail, lantern glow";
    let cut = truncate_at_word_boundary(utf8, 16);
    assert!(cut.chars().count() <= 16);
    assert_eq!(cut, "élan — battered");
}

#[test]
fn per_character_budget_chars_scales_cleanly_across_party_sizes() {
    assert_eq!(per_character_budget_chars(1_200, 75, 0), 0);
    assert_eq!(per_character_budget_chars(1_200, 75, 5), 225);
    assert_eq!(per_character_budget_chars(1_200, 75, 8), 140);
    assert_eq!(per_character_budget_chars(1_200, 75, 10), 112);
}
