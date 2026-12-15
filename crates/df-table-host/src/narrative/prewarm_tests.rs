//! Unit tests for Phase 2B speculative 1-hop location POV pre-warming and `PrewarmRegistry`.

use super::prewarm::{
    INDOOR_FIXED_LIGHTING_BAND, LocationPrewarmScheduler, PrewarmPlateEntry, PrewarmPlateKey,
    PrewarmPriority, PrewarmRegistry, build_prewarm_batch, build_prewarm_batch_for_registry,
    build_prewarm_plate_prompt, lighting_band_for_location, location_prewarm_enabled_for,
    lookahead_lighting_bands, next_day_period, prewarm_cache_path, prewarm_plate_filename,
    prewarm_plate_stem, sanitize_prewarm_slug, stale_speculative_locations,
};
use super::scene_plate::SceneVisualStrategy;
use super::story_spine::{
    DayPeriod, LocationLightingMode, LocationPlan, LocationPov, StorySpineState, WorldTimestamp,
};
use crate::imagegen::limits::MAXIMUM_NAME_CHARS;
use crate::imagegen::model::plain_name;

fn make_pov(pov_id: &str, label: &str, camera_prompt: &str, framing_hint: &str) -> LocationPov {
    LocationPov {
        pov_id: pov_id.to_owned(),
        label: label.to_owned(),
        camera_prompt: camera_prompt.to_owned(),
        framing_hint: framing_hint.to_owned(),
    }
}

fn make_location(
    location_id: &str,
    name: &str,
    lighting_mode: LocationLightingMode,
    adjacent: &[&str],
    povs: Vec<LocationPov>,
) -> LocationPlan {
    LocationPlan {
        location_id: location_id.to_owned(),
        name: name.to_owned(),
        style_anchor: format!("weathered gothic stone masonry for {name}"),
        lighting_mode,
        adjacent_locations: adjacent.iter().map(|id| (*id).to_owned()).collect(),
        povs,
    }
}

fn sample_dungeon_spine() -> StorySpineState {
    let mut spine = StorySpineState::default();
    spine.location_plans = vec![
        make_location(
            "crypt_entry",
            "Sunken Crypt Entry",
            LocationLightingMode::IndoorFixed,
            &["bone_hall", "flooded_cistern"],
            vec![
                make_pov(
                    "establishing",
                    "Grand Crypt Stair",
                    "wide view down mossy stone stairs into the torchlit vestibule",
                    "establishing_wide",
                ),
                make_pov(
                    "approach",
                    "Iron Portcullis",
                    "mid-shot looking toward the rusted iron grate and rune-carved pillars",
                    "medium_ensemble",
                ),
                make_pov(
                    "focal",
                    "Inscription Altar",
                    "tight dramatic angle across the cracked basalt lectern",
                    "tight_dramatic",
                ),
            ],
        ),
        make_location(
            "bone_hall",
            "Ossuary Gallery",
            LocationLightingMode::IndoorFixed,
            &["crypt_entry", "boss_vault"],
            vec![
                make_pov(
                    "establishing",
                    "Ribbed Vault",
                    "wide nave lined with recessed alcoves and hanging braziers",
                    "establishing_wide",
                ),
                make_pov(
                    "dramatic",
                    "Collapsed Chancel",
                    "low angle past shattered flagstones toward the inner bronze doors",
                    "low_angle_heroic",
                ),
            ],
        ),
        make_location(
            "flooded_cistern",
            "Flooded Cistern",
            LocationLightingMode::IndoorFixed,
            &["crypt_entry"],
            vec![
                make_pov(
                    "establishing",
                    "Sunken Basin",
                    "wide shot across black still water reflecting dripping arches",
                    "establishing_wide",
                ),
                make_pov(
                    "focal",
                    "Sluice Wheel",
                    "angled view of the corroded brass sluice gate and catwalk",
                    "medium_ensemble",
                ),
            ],
        ),
        make_location(
            "boss_vault",
            "Reliquary Sanctum",
            LocationLightingMode::IndoorFixed,
            &["bone_hall"],
            vec![
                make_pov(
                    "establishing",
                    "Sanctum Dais",
                    "wide circular chamber with obsidian pillars and green brazier flame",
                    "establishing_wide",
                ),
                make_pov(
                    "dramatic",
                    "Sarcophagus Throne",
                    "low dramatic angle looking up at the elevated reliquary dais",
                    "low_angle_heroic",
                ),
            ],
        ),
    ];
    spine
}

#[test]
fn indoor_fixed_uses_single_lighting_band_regardless_of_world_clock() {
    let hours = [0_u8, 3, 6, 9, 12, 15, 18, 20, 23];
    let mut registry = PrewarmRegistry::new();
    let dawn_clock = WorldTimestamp {
        day: 1,
        hour: 6,
        minute: 15,
    };
    let key = PrewarmPlateKey::new(
        "crypt_entry",
        "establishing",
        LocationLightingMode::IndoorFixed,
        dawn_clock,
    );
    assert_eq!(key.lighting_band, INDOOR_FIXED_LIGHTING_BAND);

    registry.record(PrewarmPlateEntry {
        key: key.clone(),
        media_file: "pov-crypt_entry-establishing-indoor_fixed.png".to_owned(),
        prewarm_file: prewarm_plate_filename(&key),
        anchor_media_file: None,
    });

    for hour in hours {
        let clock = WorldTimestamp {
            day: 3,
            hour,
            minute: 45,
        };
        assert_eq!(
            lighting_band_for_location(LocationLightingMode::IndoorFixed, clock),
            INDOOR_FIXED_LIGHTING_BAND
        );
        assert_eq!(
            lookahead_lighting_bands(LocationLightingMode::IndoorFixed, clock),
            vec![INDOOR_FIXED_LIGHTING_BAND.to_owned()]
        );
        assert_eq!(
            registry
                .lookup_cached_pov(
                    "CRYPT_ENTRY",
                    "Establishing",
                    LocationLightingMode::IndoorFixed,
                    clock,
                )
                .as_deref(),
            Some("pov-crypt_entry-establishing-indoor_fixed.png"),
            "indoor_fixed plate must hit cache at hour {hour}"
        );
    }
}

#[test]
fn outdoor_windowed_keys_by_day_period_and_supports_lookahead() {
    let morning = WorldTimestamp {
        day: 1,
        hour: 9,
        minute: 0,
    };
    let dusk = WorldTimestamp {
        day: 1,
        hour: 18,
        minute: 30,
    };
    let late_morning = WorldTimestamp {
        day: 1,
        hour: 11,
        minute: 0,
    };

    assert_eq!(
        lighting_band_for_location(LocationLightingMode::OutdoorWindowed, morning),
        DayPeriod::Morning.key()
    );
    assert_eq!(
        lighting_band_for_location(LocationLightingMode::OutdoorWindowed, dusk),
        DayPeriod::Dusk.key()
    );

    // 09:00 + 120m = 11:00 (still Morning) -> single band.
    assert_eq!(
        lookahead_lighting_bands(LocationLightingMode::OutdoorWindowed, morning),
        vec!["morning".to_owned()]
    );
    // 11:00 + 120m = 13:00 (Midday) -> current + next band.
    assert_eq!(
        lookahead_lighting_bands(LocationLightingMode::OutdoorWindowed, late_morning),
        vec!["morning".to_owned(), "midday".to_owned()]
    );

    // Cyclic next_day_period covers all 8 periods cleanly.
    assert_eq!(next_day_period(DayPeriod::Dawn), DayPeriod::Morning);
    assert_eq!(next_day_period(DayPeriod::Midnight), DayPeriod::Dawn);

    let mut registry = PrewarmRegistry::new();
    let key = PrewarmPlateKey::new(
        "lantern_crossroads",
        "establishing",
        LocationLightingMode::OutdoorWindowed,
        morning,
    );
    registry.record(PrewarmPlateEntry {
        key: key.clone(),
        media_file: "pov-lantern_crossroads-establishing-morning.png".to_owned(),
        prewarm_file: prewarm_plate_filename(&key),
        anchor_media_file: None,
    });

    assert_eq!(
        registry
            .lookup_cached_pov(
                "lantern_crossroads",
                "establishing",
                LocationLightingMode::OutdoorWindowed,
                morning,
            )
            .as_deref(),
        Some("pov-lantern_crossroads-establishing-morning.png")
    );
    assert_eq!(
        registry.lookup_cached_pov(
            "lantern_crossroads",
            "establishing",
            LocationLightingMode::OutdoorWindowed,
            dusk,
        ),
        None
    );
}

#[test]
fn build_prewarm_batch_prioritizes_current_before_adjacent_and_anchors_povs() {
    let spine = sample_dungeon_spine();
    let clock = WorldTimestamp {
        day: 1,
        hour: 10,
        minute: 0,
    };

    let batch = build_prewarm_batch(&spine, "crypt_entry", clock);
    // 3 POVs in crypt_entry + 2 in bone_hall + 2 in flooded_cistern = 7 (boss_vault is 2 hops).
    assert_eq!(batch.len(), 7);

    let summary: Vec<(&str, &str, PrewarmPriority, Option<&str>)> = batch
        .iter()
        .map(|task| {
            (
                task.key.location_id.as_str(),
                task.key.pov_id.as_str(),
                task.priority,
                task.anchor_pov_id.as_deref(),
            )
        })
        .collect();

    assert_eq!(
        summary,
        vec![
            (
                "crypt_entry",
                "establishing",
                PrewarmPriority::CurrentLocation,
                None,
            ),
            (
                "crypt_entry",
                "approach",
                PrewarmPriority::CurrentLocation,
                Some("establishing"),
            ),
            (
                "crypt_entry",
                "focal",
                PrewarmPriority::CurrentLocation,
                Some("establishing"),
            ),
            (
                "bone_hall",
                "establishing",
                PrewarmPriority::AdjacentLocation,
                None,
            ),
            (
                "bone_hall",
                "dramatic",
                PrewarmPriority::AdjacentLocation,
                Some("establishing"),
            ),
            (
                "flooded_cistern",
                "establishing",
                PrewarmPriority::AdjacentLocation,
                None,
            ),
            (
                "flooded_cistern",
                "focal",
                PrewarmPriority::AdjacentLocation,
                Some("establishing"),
            ),
        ]
    );

    assert!(batch[0].is_anchor());
    assert!(!batch[1].is_anchor());
    assert!(
        batch
            .iter()
            .all(|task| task.key.location_id != "boss_vault"),
        "2-hop locations must not be included in 1-hop prewarm batch"
    );
}

#[test]
fn build_prewarm_batch_skips_already_cached_povs() {
    let spine = sample_dungeon_spine();
    let clock = WorldTimestamp {
        day: 1,
        hour: 14,
        minute: 0,
    };

    let mut registry = PrewarmRegistry::new();
    for (loc, pov) in [
        ("crypt_entry", "establishing"),
        ("bone_hall", "establishing"),
    ] {
        let key = PrewarmPlateKey::with_band(loc, pov, INDOOR_FIXED_LIGHTING_BAND);
        registry.record(PrewarmPlateEntry {
            key: key.clone(),
            media_file: prewarm_plate_filename(&key),
            prewarm_file: prewarm_plate_filename(&key),
            anchor_media_file: None,
        });
    }

    let filtered = build_prewarm_batch_for_registry(&spine, "crypt_entry", clock, Some(&registry));
    assert_eq!(filtered.len(), 5);
    assert!(
        filtered
            .iter()
            .all(|task| !(task.key.location_id == "crypt_entry"
                && task.key.pov_id == "establishing")),
        "cached POV 1 must be skipped"
    );
    // POV 2 of crypt_entry still retains anchor_pov_id = Some("establishing") so it references the
    // cached POV 1 PNG!
    assert_eq!(filtered[0].key.location_id, "crypt_entry");
    assert_eq!(filtered[0].key.pov_id, "approach");
    assert_eq!(filtered[0].anchor_pov_id.as_deref(), Some("establishing"));

    // filter_uncached produces the identical task list from an unfiltered batch.
    let full = build_prewarm_batch(&spine, "crypt_entry", clock);
    assert_eq!(registry.filter_uncached(full), filtered);
}

#[test]
fn switching_current_location_identifies_stale_out_of_range_speculative_locations() {
    let spine = sample_dungeon_spine();
    let clock = WorldTimestamp {
        day: 1,
        hour: 11,
        minute: 0,
    };

    let in_flight = ["crypt_entry", "bone_hall", "flooded_cistern"];

    // Party moves from crypt_entry -> bone_hall (adjacent: crypt_entry, boss_vault).
    // flooded_cistern is now outside {bone_hall} ∪ adjacent_locations and must be cancelled.
    let plan_at_bone_hall = spine.prewarm_plan("bone_hall", clock);
    let stale_after_first_move =
        stale_speculative_locations(in_flight, "bone_hall", &plan_at_bone_hall);
    assert_eq!(stale_after_first_move, vec!["flooded_cistern".to_owned()]);

    // Party advances from bone_hall -> boss_vault (adjacent: bone_hall only).
    // Both crypt_entry and flooded_cistern are now out of range.
    let plan_at_boss_vault = spine.prewarm_plan("boss_vault", clock);
    let stale_after_second_move =
        stale_speculative_locations(in_flight, "boss_vault", &plan_at_boss_vault);
    assert_eq!(
        stale_after_second_move,
        vec!["crypt_entry".to_owned(), "flooded_cistern".to_owned()]
    );
}

#[test]
fn prewarm_registry_atomic_save_and_load_round_trip() {
    let dir = tempfile::tempdir().expect("tempdir");

    // Loading before any cache file exists succeeds with an empty registry.
    let initial = PrewarmRegistry::load_from_dir(dir.path()).expect("load missing cache");
    assert!(initial.is_empty());

    let mut registry = PrewarmRegistry::new();
    let key1 =
        PrewarmPlateKey::with_band("crypt_entry", "establishing", INDOOR_FIXED_LIGHTING_BAND);
    let key2 = PrewarmPlateKey::with_band("crypt_entry", "approach", INDOOR_FIXED_LIGHTING_BAND);
    let key3 = PrewarmPlateKey::with_band("lantern_crossroads", "establishing", "dusk");

    registry.record(PrewarmPlateEntry {
        key: key1.clone(),
        media_file: "pov-crypt_entry-establishing-indoor_fixed.png".to_owned(),
        prewarm_file: prewarm_plate_filename(&key1),
        anchor_media_file: None,
    });
    registry.record(PrewarmPlateEntry {
        key: key2.clone(),
        media_file: "pov-crypt_entry-approach-indoor_fixed.png".to_owned(),
        prewarm_file: prewarm_plate_filename(&key2),
        anchor_media_file: Some("pov-crypt_entry-establishing-indoor_fixed.png".to_owned()),
    });
    registry.record(PrewarmPlateEntry {
        key: key3.clone(),
        media_file: "pov-lantern_crossroads-establishing-dusk.png".to_owned(),
        prewarm_file: prewarm_plate_filename(&key3),
        anchor_media_file: None,
    });

    registry.save_to_dir(dir.path()).expect("atomic save");
    assert!(prewarm_cache_path(dir.path()).is_file());

    let loaded = PrewarmRegistry::load_from_dir(dir.path()).expect("reload cache");
    assert_eq!(loaded, registry);
    assert_eq!(loaded.len(), 3);

    let scheduler = LocationPrewarmScheduler::load_or_new(dir.path());
    assert_eq!(scheduler.registry_len(), 3);
    assert_eq!(
        scheduler
            .lookup_cached_pov(
                "crypt_entry",
                "approach",
                LocationLightingMode::IndoorFixed,
                WorldTimestamp {
                    day: 9,
                    hour: 22,
                    minute: 0,
                },
            )
            .as_deref(),
        Some("pov-crypt_entry-approach-indoor_fixed.png")
    );
    assert_eq!(
        scheduler
            .lookup_cached_pov(
                "lantern_crossroads",
                "establishing",
                LocationLightingMode::OutdoorWindowed,
                WorldTimestamp {
                    day: 2,
                    hour: 18,
                    minute: 0,
                },
            )
            .as_deref(),
        Some("pov-lantern_crossroads-establishing-dusk.png")
    );
}

#[test]
fn location_prewarm_toggle_prompt_and_slug_helpers() {
    assert!(location_prewarm_enabled_for(
        SceneVisualStrategy::Composition,
        None
    ));
    assert!(location_prewarm_enabled_for(
        SceneVisualStrategy::Composition,
        Some("true")
    ));
    assert!(!location_prewarm_enabled_for(
        SceneVisualStrategy::Composition,
        Some("false")
    ));
    assert!(!location_prewarm_enabled_for(
        SceneVisualStrategy::Composition,
        Some("0")
    ));
    assert!(!location_prewarm_enabled_for(
        SceneVisualStrategy::FullScreenReference,
        None
    ));
    assert!(!location_prewarm_enabled_for(
        SceneVisualStrategy::FullScreenReference,
        Some("true")
    ));

    // Sanitized stems always pass ImageRequest's plain_name check even for long/messy inputs.
    assert_eq!(
        sanitize_prewarm_slug("  Wayfarer's Rest!! "),
        "wayfarer-s-rest"
    );
    let huge_key = PrewarmPlateKey::with_band(
        &"deep_forgotten_catacomb_".repeat(15),
        &"dramatic_low_angle_".repeat(6),
        INDOOR_FIXED_LIGHTING_BAND,
    );
    let stem = prewarm_plate_stem(&huge_key);
    assert!(stem.len() <= MAXIMUM_NAME_CHARS);
    assert!(plain_name(&stem), "stem {stem:?} must satisfy plain_name");

    // Prompt checks: IndoorFixed omits Time & weather; OutdoorWindowed includes it; anchored POV
    // includes architectural continuity directive.
    let spine = sample_dungeon_spine();
    let clock = WorldTimestamp {
        day: 1,
        hour: 18,
        minute: 15,
    };
    let batch = build_prewarm_batch(&spine, "crypt_entry", clock);
    let pov1_prompt = build_prewarm_plate_prompt(&batch[0], clock, "driving rain", false);
    assert!(pov1_prompt.contains("Empty atmospheric environment plate only"));
    assert!(pov1_prompt.contains("Visual style anchor:"));
    assert!(pov1_prompt.contains("Camera POV: establishing"));
    assert!(!pov1_prompt.contains("Time & weather:"));

    let pov2_prompt = build_prewarm_plate_prompt(&batch[1], clock, "driving rain", true);
    assert!(pov2_prompt.contains("Architectural continuity:"));
    assert!(pov2_prompt.contains("Camera POV: approach"));

    let mut outdoor_spine = StorySpineState::default();
    outdoor_spine.location_plans = vec![make_location(
        "lantern_crossroads",
        "Lantern Crossroads",
        LocationLightingMode::OutdoorWindowed,
        &[],
        vec![make_pov(
            "establishing",
            "Crossroads Signpost",
            "wide cobbled intersection with timber inn facade",
            "establishing_wide",
        )],
    )];
    let outdoor_batch = build_prewarm_batch(&outdoor_spine, "lantern_crossroads", clock);
    let outdoor_prompt = build_prewarm_plate_prompt(&outdoor_batch[0], clock, "misty dusk", false);
    assert!(outdoor_prompt.contains("Time & weather:"));
    assert!(outdoor_prompt.contains("(dusk)"));
}
