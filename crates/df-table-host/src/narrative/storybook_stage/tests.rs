//! Unit tests for Storybook Stage visual helpers, PNG transparency validation, height scaling,
//! crowd depth-layer staggering, disguise registry, and Lua nameplate config parsing.

use super::{
    LISTENER_STAGE_Y, SPEAKER_STAGE_Y, StagedActorInput, compute_character_scale_pct,
    has_transparent_corners, is_actor_disguised, parse_show_stage_nameplates_lua,
    resolve_storybook_stage, set_actor_disguised, visual_condition_indicates_disguise,
};

fn write_test_png(path: &std::path::Path, width: u32, height: u32, rgba: &[u8]) {
    let file = std::fs::File::create(path).expect("create test PNG");
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("write PNG header");
    writer.write_image_data(rgba).expect("write PNG data");
}

#[test]
fn has_transparent_corners_rejects_opaque_backdrop_and_accepts_cutout() {
    let temp = tempfile::TempDir::new().expect("tempdir");
    let opaque_path = temp.path().join("opaque.png");
    let cutout_path = temp.path().join("cutout.png");

    // Solid opaque 8x8 RGBA studio backdrop -> must be rejected.
    let opaque_rgba = vec![200u8, 180, 160, 255].repeat(8 * 8);
    write_test_png(&opaque_path, 8, 8, &opaque_rgba);
    assert!(!has_transparent_corners(&opaque_path));

    // Transparent corners with centered opaque body -> must be accepted.
    let mut cutout_rgba = vec![0u8; 8 * 8 * 4];
    for y in 2..6 {
        for x in 2..6 {
            let idx = (y * 8 + x) * 4;
            cutout_rgba[idx..idx + 4].copy_from_slice(&[140, 110, 90, 255]);
        }
    }
    write_test_png(&cutout_path, 8, 8, &cutout_rgba);
    assert!(has_transparent_corners(&cutout_path));
}

#[test]
fn compute_character_scale_pct_scales_gnome_human_and_goliath() {
    // 3'5" (41 in) Gnome -> 62..=70%
    let gnome = compute_character_scale_pct("Gnome", Some(41));
    assert!((62..=70).contains(&gnome), "expected 62..=70, got {gnome}");

    // 6'0" (72 in) Human -> 100%
    assert_eq!(compute_character_scale_pct("Human", Some(72)), 100);

    // 7'0" (84 in) Goliath -> 105..=112%
    let goliath = compute_character_scale_pct("Goliath", Some(84));
    assert!(
        (105..=112).contains(&goliath),
        "expected 105..=112, got {goliath}"
    );

    // Species fallback when height is omitted
    assert_eq!(compute_character_scale_pct("Gnome", None), 64);
    assert_eq!(compute_character_scale_pct("Goliath", None), 108);
    assert_eq!(compute_character_scale_pct("Human", None), 100);
}

#[test]
fn crowd_stage_staggers_depth_layers_and_separates_active_speaker() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let make_actor =
        |key: &str, name: &str, is_hero: bool, speaking: bool, layer: &str| StagedActorInput {
            actor_key: key.to_owned(),
            display_name: name.to_owned(),
            dominant_emotion: "trust".to_owned(),
            speaking,
            speech_beat: 0,
            fallback_picture: None,
            is_party_hero: is_hero,
            layer: layer.to_owned(),
            damage_state: "none".to_owned(),
            scale_pct: 100,
            player_label: None,
        };
    let actors = vec![
        make_actor("hero-1", "Kael", true, false, "foreground"),
        make_actor("hero-2", "Lyra", true, false, "foreground"),
        make_actor("npc-1", "Maren", false, false, "foreground"),
        make_actor("npc-2", "Tobin", false, false, "foreground"),
        make_actor("npc-3", "Elsie", false, true, "background"),
        make_actor("npc-4", "Bram", false, false, "foreground"),
        make_actor("npc-5", "Sera", false, false, "foreground"),
        make_actor("npc-6", "Oren", false, false, "foreground"),
    ];

    let plan = resolve_storybook_stage(dir.path(), "market_arch", "establishing", &actors);
    assert_eq!(plan.figures.len(), 8);

    let speaker = plan
        .figures
        .iter()
        .find(|fig| fig.actor_key == "npc-3")
        .expect("speaking NPC present");
    assert_eq!(speaker.layer, "foreground");
    assert!(speaker.speaking);

    let fg_others: Vec<_> = plan
        .figures
        .iter()
        .filter(|fig| fig.actor_key != "npc-3" && fig.layer == "foreground")
        .collect();
    let bg_npcs: Vec<_> = plan
        .figures
        .iter()
        .filter(|fig| fig.layer == "background")
        .collect();
    assert!(
        !bg_npcs.is_empty(),
        "excess crowd NPCs must stagger into background"
    );

    // Speaker must have higher z-index and clear horizontal separation from all other
    // foreground figures.
    for other in &fg_others {
        assert!(speaker.z_index > other.z_index);
        assert!(
            (speaker.x_percent - other.x_percent).abs() >= 14.0,
            "speaker at {} too close to {} at {}",
            speaker.x_percent,
            other.actor_key,
            other.x_percent
        );
    }

    // Background crowd spreads across center-to-right stage width instead of crowding one edge.
    let min_bg_x = bg_npcs
        .iter()
        .map(|fig| fig.x_percent)
        .fold(f32::INFINITY, f32::min);
    let max_bg_x = bg_npcs
        .iter()
        .map(|fig| fig.x_percent)
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        max_bg_x - min_bg_x >= 30.0,
        "expected wide background crowd spread, got {min_bg_x}..={max_bg_x}"
    );
}

#[test]
fn disguise_registry_and_visual_condition_flag_staged_hero() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    assert!(visual_condition_indicates_disguise(
        "Disguise Self: disguised as a dockworker"
    ));
    assert!(visual_condition_indicates_disguise(
        "arcane illusion glamour"
    ));
    assert!(!visual_condition_indicates_disguise("mud-splattered cloak"));

    let key = "hero-disguise-test-99";
    set_actor_disguised(key, true);
    assert!(is_actor_disguised(key));

    let actors = vec![StagedActorInput {
        actor_key: key.to_owned(),
        display_name: "Vex".to_owned(),
        dominant_emotion: "trust".to_owned(),
        speaking: false,
        speech_beat: 0,
        fallback_picture: None,
        is_party_hero: true,
        layer: "foreground".to_owned(),
        damage_state: "none".to_owned(),
        scale_pct: 100,
        player_label: Some("Vex".to_owned()),
    }];
    let plan = resolve_storybook_stage(dir.path(), "harbor", "establishing", &actors);
    assert_eq!(plan.figures.len(), 1);
    assert!(plan.figures[0].disguised);
    assert_eq!(
        plan.figures[0].fields_map().get("disguised"),
        Some(&serde_json::Value::Bool(true))
    );
    assert!(LISTENER_STAGE_Y <= 80.0 && SPEAKER_STAGE_Y <= 80.0);

    set_actor_disguised(key, false);
    assert!(!is_actor_disguised(key));
}

#[test]
fn parse_show_stage_nameplates_lua_defaults_off_and_honors_live_toggle() {
    assert!(!parse_show_stage_nameplates_lua(""));
    assert!(!parse_show_stage_nameplates_lua(
        "M.show_stage_nameplates = false\n"
    ));
    assert!(!parse_show_stage_nameplates_lua(
        "-- M.show_stage_nameplates = true\nM.show_stage_nameplates = false\n"
    ));
    assert!(parse_show_stage_nameplates_lua(
        "M.show_stage_nameplates = true\n"
    ));
}
