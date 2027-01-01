//! Unit tests for scene-plate prompt composition, candidate identification, and visual strategies.

mod scene_plate_p0_tests {
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::sync::Arc;

    use df_imagery::sheet_view::SheetView;

    use super::super::cast::cast_sheet_options_for_shot;
    use super::super::policy::{CameraShot, camera_shot_from_prompt};
    use super::super::prompts::{
        RoomPlatePromptInput, TurnPlatePromptInput, build_room_plate_prompt_with_context,
        build_turn_plate_prompt_with_context,
    };
    use super::super::sam_regions::build_identify_candidates;
    use crate::narrative::turn_loop::{DamageState, SceneNpc, StageLayer};
    use crate::persona::story::{Story, story_path, write_story};
    use crate::seat::live_state::{LiveSessionCheckpoint, save_checkpoint};
    use crate::speech::{VoiceAge, VoiceGender};
    use crate::state::AppState;
    use crate::world::atlas::{PartyStaging, RoomBlueprint, RoomState, RoomZone, ScreenPosition};

    fn test_app_state(dir: &Path) -> Arc<AppState> {
        let assets = dir.join("assets");
        let pkg = dir.join("pkg");
        std::fs::create_dir_all(&assets).expect("assets dir");
        std::fs::create_dir_all(&pkg).expect("pkg dir");
        let log = Arc::new(crate::event_log::EventLog::default());
        Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.to_path_buf(),
            crate::playground::PlaygroundFiles::new(assets, pkg),
        ))
    }

    #[test]
    fn build_identify_candidates_ignores_stale_story_json_in_free_roam_and_reads_it_in_story_mode()
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let app = test_app_state(dir.path());
        std::fs::create_dir_all(app.seats().directory()).expect("players dir");

        let stale_story: Story = serde_json::from_str(
            r#"{
              "title": "Leftover Story",
              "hook": "Stale hook",
              "truth": "Stale truth",
              "culprit": "stale_merchant",
              "motive": "Debt",
              "scenes": [{
                "id": "opening", "place": "Square", "dressing": [],
                "danger": "Watch", "music": "Calm"
              }],
              "characters": [{
                "id": "stale_merchant",
                "name": "Oswin Tarr",
                "new": true,
                "part": "framer",
                "role": "Harbour merchant",
                "look": "stout merchant in a blue cloak",
                "guidance": {
                  "hooks": [], "threads": [], "must_establish": [], "must_avoid": [],
                  "latitude": "guided"
                },
                "secrets": []
              }],
              "evidence": [],
              "beats": []
            }"#,
        )
        .expect("story json");
        write_story(&story_path(&app), &stale_story).expect("write stale story.json");

        let free_roam_npc = SceneNpc {
            name: "Mera Flint".to_owned(),
            look: "broad-shouldered tavern keeper in a wool apron".to_owned(),
            voice_gender: VoiceGender::Female,
            voice_age: VoiceAge::Adult,
            stage_layer: StageLayer::Foreground,
            damage_state: DamageState::None,
        };

        // Free Roam mode must NOT leak `stale_merchant` from leftover `story.json`.
        let free_roam_cp = LiveSessionCheckpoint {
            in_play: true,
            adventure_mode: "free_roam".to_owned(),
            ..Default::default()
        };
        save_checkpoint(&app, &free_roam_cp);
        let free_roam_candidates =
            build_identify_candidates(&app, &[], std::slice::from_ref(&free_roam_npc));
        assert!(
            free_roam_candidates
                .iter()
                .any(|c| c.display_name.as_deref() == Some("Mera Flint"))
        );
        assert!(
            !free_roam_candidates
                .iter()
                .any(|c| c.name == "stale_merchant"),
            "Free Roam must not leak stale Story Mode NPCs: {free_roam_candidates:?}"
        );

        // Story Mode DOES include `story.json` characters as identify candidates.
        let story_cp = LiveSessionCheckpoint {
            in_play: true,
            adventure_mode: "story".to_owned(),
            ..Default::default()
        };
        save_checkpoint(&app, &story_cp);
        let story_candidates = build_identify_candidates(&app, &[], &[free_roam_npc]);
        assert!(
            story_candidates.iter().any(|c| c.name == "stale_merchant"),
            "Story Mode must still consult story.json: {story_candidates:?}"
        );
    }

    #[test]
    fn camera_shot_from_prompt_matches_every_shot_and_drives_cast_sheet_view() {
        for shot in CameraShot::ALL {
            let prompt = build_turn_plate_prompt_with_context(TurnPlatePromptInput {
                location: "Salt Lantern Pier",
                visual_prompt: "Lantern light glints on wet planks.",
                heroes: &[],
                scene_npcs: &[],
                npc_conditions: &BTreeMap::new(),
                editing_base: false,
                camera_shot: shot,
                world_clock: None,
                cast_sheet_tags: None,
            });
            let resolved = camera_shot_from_prompt(&prompt);
            assert_eq!(resolved, shot);
            let options = cast_sheet_options_for_shot(resolved);
            let expected_view = match shot {
                CameraShot::TwoShot | CameraShot::TightDramatic => SheetView::Front,
                _ => SheetView::ThreeQuarter,
            };
            assert_eq!(options.tile_view, expected_view);
        }
        assert_eq!(
            camera_shot_from_prompt("Custom fallback prompt"),
            CameraShot::MediumEnsemble
        );
    }

    #[test]
    fn build_turn_plate_prompt_includes_present_npc_look_without_portrait_or_condition() {
        let npcs = vec![
            SceneNpc {
                name: "Orrin Pike".to_owned(),
                look: "wiry harbor watchman in a salt-stained oilskin coat".to_owned(),
                voice_gender: VoiceGender::Male,
                voice_age: VoiceAge::Elder,
                stage_layer: StageLayer::Foreground,
                damage_state: DamageState::None,
            },
            SceneNpc {
                name: "Unnamed Shadow".to_owned(),
                look: "   ".to_owned(),
                voice_gender: VoiceGender::Neutral,
                voice_age: VoiceAge::Adult,
                stage_layer: StageLayer::Foreground,
                damage_state: DamageState::None,
            },
        ];
        let prompt = build_turn_plate_prompt_with_context(TurnPlatePromptInput {
            location: "Harbor Watchhouse",
            visual_prompt: "The watchman taps a brass ledger with a gloved finger.",
            heroes: &[],
            scene_npcs: &npcs,
            npc_conditions: &BTreeMap::new(),
            editing_base: false,
            camera_shot: CameraShot::TwoShot,
            world_clock: None,
            cast_sheet_tags: None,
        });
        assert!(
            prompt.contains("elderly man, wiry harbor watchman in a salt-stained oilskin coat"),
            "unblueprinted room prompt must describe present NPC look: {prompt}"
        );
        assert!(
            !prompt.contains("a figure"),
            "blank-look NPC with no condition/tag should not add placeholder text: {prompt}"
        );
    }

    #[test]
    fn build_room_plate_prompt_includes_blueprint_discovered_features() {
        let mut blueprint = RoomBlueprint {
            architecture: "Timber tavern hall with low oak beams.".to_owned(),
            lighting: "Amber hearth glow.".to_owned(),
            palette: "Smoked oak and brass.".to_owned(),
            entry_threshold: "Heavy plank front door.".to_owned(),
            zones: vec![RoomZone {
                id: "stone_hearth".to_owned(),
                name: "Stone Hearth".to_owned(),
                screen_position: ScreenPosition::Left,
                description: "Wide stone fireplace.".to_owned(),
            }],
            discovered_features: Vec::new(),
        };
        assert!(blueprint.append_feature(
            "Hidden brass trapdoor cracked open behind the hearth stones".to_owned()
        ));
        let room_state = RoomState {
            party_staging: PartyStaging::Threshold {
                entrance: "Heavy plank front door.".to_owned(),
            },
            occupants: Vec::new(),
            state_changes: Vec::new(),
        };
        let prompt = build_room_plate_prompt_with_context(
            RoomPlatePromptInput {
                place_name: "Wayfarer's Rest",
                blueprint: &blueprint,
                room_state: &room_state,
                visual_beat: "The party peers behind the warm hearth.",
                heroes: &[],
                npc_conditions: &BTreeMap::new(),
                editing_base: false,
                camera_shot: CameraShot::EstablishingWide,
            },
            None,
            None,
        );
        assert!(
            prompt.contains(
                "Discovered room features: Hidden brass trapdoor cracked open behind the hearth \
                 stones."
            ),
            "room plate prompt must render discovered_features visually: {prompt}"
        );
    }
}

mod scene_visual_strategy_tests {
    use super::super::cache::{background_plate_cache_key, lighting_band_from_clock};
    use super::super::cast::{SeatedHeroVisual, resolve_plate_reference_plan};
    use super::super::policy::{
        CameraShot, SceneVisualStrategy, scene_visual_strategy_from_str,
        should_render_composition_plate,
    };
    use super::super::prompts::{
        BackgroundPlatePromptInput, COMPOSITION_EMPTY_ENVIRONMENT_DIRECTION,
        HOUSE_EYE_LINE_DIRECTION, HOUSE_POSTURE_DIRECTION, MAXIMUM_SCENE_PROMPT_CHARS,
        build_composition_background_prompt, house_avoid_terms_for_strategy,
    };
    use crate::narrative::story_spine::{DayPeriod, WorldClock};
    use crate::world::atlas::{
        PartyStaging, RoomBlueprint, RoomOccupant, RoomState, RoomZone, ScreenPosition,
    };

    #[test]
    fn scene_visual_strategy_defaults_to_composition_and_parses_all_aliases() {
        assert_eq!(
            SceneVisualStrategy::default(),
            SceneVisualStrategy::Composition
        );
        assert_eq!(
            scene_visual_strategy_from_str(None),
            SceneVisualStrategy::Composition
        );
        for raw in ["", "   ", "unknown", "c", "invalid_mode"] {
            assert_eq!(
                scene_visual_strategy_from_str(Some(raw)),
                SceneVisualStrategy::Composition,
                "invalid/blank value {raw:?} must fall back to Composition"
            );
        }
        for raw in ["composition", "Composition", " storybook ", "a", "A"] {
            assert_eq!(
                scene_visual_strategy_from_str(Some(raw)),
                SceneVisualStrategy::Composition,
                "composition alias {raw:?} must resolve to Composition"
            );
        }
        for raw in [
            "full_screen_reference",
            "FULL_SCREEN_REFERENCE",
            "full_screen",
            "fullscreen",
            " reference ",
            "b",
            "B",
        ] {
            assert_eq!(
                scene_visual_strategy_from_str(Some(raw)),
                SceneVisualStrategy::FullScreenReference,
                "full-screen alias {raw:?} must resolve to FullScreenReference"
            );
        }
    }

    #[test]
    fn composition_background_prompt_enforces_empty_environment_and_omits_characters() {
        let blueprint = RoomBlueprint {
            architecture: "Timber tavern hall with low oak beams.".to_owned(),
            lighting: "Amber hearth glow.".to_owned(),
            palette: "Smoked oak and brass.".to_owned(),
            entry_threshold: "Heavy plank front door.".to_owned(),
            zones: vec![RoomZone {
                id: "stone_hearth".to_owned(),
                name: "Stone Hearth".to_owned(),
                screen_position: ScreenPosition::Left,
                description: "Wide stone fireplace.".to_owned(),
            }],
            discovered_features: vec!["Scorched lantern hook above the mantel".to_owned()],
        };
        let room_state = RoomState {
            party_staging: PartyStaging::Threshold {
                entrance: "Heavy plank front door.".to_owned(),
            },
            occupants: vec![RoomOccupant {
                name: "Mera Flint".to_owned(),
                look: "broad-shouldered tavern keeper in a wool apron".to_owned(),
                voice_gender: Some("female".to_owned()),
                voice_age: Some("adult".to_owned()),
                portrait_media: None,
                zone_id: "stone_hearth".to_owned(),
                activity: "polishing pewter mugs".to_owned(),
            }],
            state_changes: vec!["Overturned ale barrel near the cellar stairs".to_owned()],
        };
        let clock = WorldClock {
            day: 2,
            hour: 19,
            minute: 15,
            period: DayPeriod::Dusk,
            weather: "steady rain".to_owned(),
        };

        let prompt = build_composition_background_prompt(BackgroundPlatePromptInput {
            location: "Wayfarer's Rest",
            atmosphere: "Warm smoke curls beneath the rafters as rain taps the shuttered glass.",
            blueprint: Some(&blueprint),
            room_state: Some(&room_state),
            camera_shot: CameraShot::EstablishingWide,
            world_clock: Some(&clock),
            pov_id: Some("hearth_corner"),
            style_anchor: Some("warm chiaroscuro candlelight"),
        });

        assert!(prompt.chars().count() <= MAXIMUM_SCENE_PROMPT_CHARS);
        assert!(
            prompt.contains(COMPOSITION_EMPTY_ENVIRONMENT_DIRECTION),
            "composition prompt must include explicit empty-environment directive: {prompt}"
        );
        assert!(prompt.contains("Strictly NO people, NO heroes, NO NPCs"));
        assert!(prompt.contains("staged character cutouts"));
        assert!(prompt.contains("Photorealistic live-action dark-fantasy cinema"));
        assert!(prompt.contains("35mm cinema lens"));
        assert!(prompt.contains("oil-paint brushstrokes"));
        assert!(prompt.contains("Camera POV: hearth_corner."));
        assert!(prompt.contains("Visual style anchor: warm chiaroscuro candlelight."));
        assert!(prompt.contains("Architecture: Timber tavern hall with low oak beams."));
        assert!(prompt.contains("Overturned ale barrel near the cellar stairs"));
        assert!(
            !prompt.contains("Mera Flint")
                && !prompt.contains("wool apron")
                && !prompt.contains("Room occupants:")
                && !prompt.contains("People in the scene:")
                && !prompt.contains("Party staging:")
                && !prompt.contains(HOUSE_EYE_LINE_DIRECTION)
                && !prompt.contains(HOUSE_POSTURE_DIRECTION),
            "composition prompt must omit all characters and character staging directives: {prompt}"
        );
    }

    #[test]
    fn background_plate_cache_key_and_trigger_skip_redundant_dialogue_renders() {
        let clock_morning = WorldClock::default();
        let clock_dusk = WorldClock {
            day: 1,
            hour: 19,
            minute: 0,
            period: DayPeriod::Dusk,
            weather: "cool morning mist".to_owned(),
        };
        let band_morning = lighting_band_from_clock(Some(&clock_morning));
        let band_dusk = lighting_band_from_clock(Some(&clock_dusk));

        let key_a = background_plate_cache_key(
            "Wayfarer's Rest",
            Some("Hearth Corner"),
            Some(&band_morning),
        );
        let key_b = background_plate_cache_key(
            "  wayfarer's   rest  ",
            Some("hearth_corner"),
            Some(&band_morning),
        );
        assert_eq!(key_a, key_b, "cache key must be deterministic");

        let key_other_pov =
            background_plate_cache_key("Wayfarer's Rest", Some("Bar Counter"), Some(&band_morning));
        let key_other_light =
            background_plate_cache_key("Wayfarer's Rest", Some("Hearth Corner"), Some(&band_dusk));
        assert_ne!(key_a, key_other_pov);
        assert_ne!(key_a, key_other_light);

        // Same room, same POV, same lighting band (pure dialogue beat) -> skip render.
        assert!(!should_render_composition_plate(
            false, false, true, false, true
        ));
        // Location change -> render.
        assert!(should_render_composition_plate(
            true, false, true, false, true
        ));
        // POV or lighting band changed (cache key mismatch) -> render.
        assert!(should_render_composition_plate(
            false, false, true, false, false
        ));
        // Physical room disruption -> render.
        assert!(should_render_composition_plate(
            false, false, true, true, true
        ));
        // Missing anchor -> render.
        assert!(should_render_composition_plate(
            false, false, false, false, true
        ));
    }

    #[test]
    fn resolve_plate_reference_plan_skips_refs_in_composition_and_preserves_full_screen() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("ref-hero-1.png"), b"png").expect("ref 1");
        std::fs::write(dir.path().join("ref-hero-2.png"), b"png").expect("ref 2");

        let heroes = vec![
            SeatedHeroVisual {
                seat: Some(1),
                persona_id: "hero-1".to_owned(),
                display_name: "Aria".to_owned(),
                species: "Elf".to_owned(),
                class: "Ranger".to_owned(),
                description: "elf ranger in green cloak".to_owned(),
                reference_picture: Some("ref-hero-1.png".to_owned()),
                visual_condition: None,
            },
            SeatedHeroVisual {
                seat: Some(2),
                persona_id: "hero-2".to_owned(),
                display_name: "Bram".to_owned(),
                species: "Dwarf".to_owned(),
                class: "Fighter".to_owned(),
                description: "dwarf fighter in battered mail".to_owned(),
                reference_picture: Some("ref-hero-2.png".to_owned()),
                visual_condition: None,
            },
        ];

        let comp_plan = resolve_plate_reference_plan(
            SceneVisualStrategy::Composition,
            dir.path(),
            None,
            &heroes,
            &[],
            4,
        );
        assert!(comp_plan.cast_sources.is_empty());
        assert!(!comp_plan.use_cast_sheet);
        assert!(comp_plan.fallback_attached_refs.is_empty());
        assert!(comp_plan.fallback_dropped_refs.is_empty());
        assert!(!comp_plan.run_sam3_scan);
        let comp_avoid =
            house_avoid_terms_for_strategy(false, SceneVisualStrategy::Composition, None);
        assert!(comp_avoid.iter().any(|term| term == "people"));
        assert!(comp_avoid.iter().any(|term| term == "heroes"));
        assert!(
            comp_avoid
                .iter()
                .any(|term| term == "foreground silhouettes")
        );

        let full_plan = resolve_plate_reference_plan(
            SceneVisualStrategy::FullScreenReference,
            dir.path(),
            None,
            &heroes,
            &[],
            4,
        );
        assert_eq!(full_plan.cast_sources.len(), 2);
        assert!(!full_plan.use_cast_sheet);
        assert_eq!(
            full_plan.fallback_attached_refs,
            vec!["ref-hero-1.png".to_owned(), "ref-hero-2.png".to_owned()]
        );
        assert!(full_plan.fallback_dropped_refs.is_empty());
        assert!(full_plan.run_sam3_scan);
        let full_avoid =
            house_avoid_terms_for_strategy(false, SceneVisualStrategy::FullScreenReference, None);
        assert!(!full_avoid.iter().any(|term| term == "people"));
    }
}
