//! Unit and integration tests for Campaign Spine, `WorldClock`, `CharacterLedger`,
//! `ActionChronicle`, `PacingGuard`, Macro vs. Tactical Clue Gate, per-seat `Act` cards
//! (`ALPHA-156`, `ALPHA-111`), and `ALPHA-134` Phase 3 Cast Sheet + `PromptBudgetConfig` wiring.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use serde_json::json;

use df_ai::text::{TextOutcome, TextReceipt};
use df_ai::text_fixture::ScriptedBackend;
use df_imagery::cast_sheet::{
    CastEntry, CastRole, CastSheetOptions, DEFAULT_GUTTER_PX, STUDIO_MATTE_RGB,
    build_cast_sheet_with_options,
};
use df_imagery::sheet_view::SheetView;
use df_narrative::StoryGenre;
use df_table::canvas::Canvas;
use df_table::kind::KindRegistry;

use super::SessionZeroConstraints;
use super::scene_plate::{
    CameraShot, RoomPlatePromptInput, SeatedHeroVisual, build_room_plate_prompt_with_context,
    cast_sheet_position_tags, collect_cast_reference_sources, ensure_cast_contact_sheet,
    should_use_cast_sheet,
};
use super::story_spine::{
    ActPhase, ActionOutcome, ActionRecord, ActionTag, AntagonistProfile, CampaignMilestone,
    CampaignSpine, CampaignSpineDelta, DayPeriod, HeroLedgerUpdate, MAXIMUM_ACTION_CHRONICLE,
    MAXIMUM_TIME_ADVANCE_MINUTES, MilestoneStatus, NpcCanonEntry, NpcCanonStatus, NpcCanonUpdate,
    NpcDisposition, PacingAdvance, PacingDirective, PacingGuard, StorySpineState, WorldClock,
    WorldTimestamp, apply_spine_turn_updates, bootstrap_campaign_spine, build_action_history_lines,
    build_character_ledger_json, clear_story_spine, load_story_spine, push_action_record,
    save_story_spine, select_npc_participated_actions, select_relevant_actions,
    select_relevant_npcs, storyteller_route_with_override,
};
use super::turn_loop::{
    DmLoopState, IncomingAction, LeadAction, LeadScope, NpcEpistemicContext, NpcSpeech,
    PartyHeroSnapshot, SceneNpc, StoryLeadUpdate, TurnFactsContext, VoiceAge, VoiceDelivery,
    VoiceGender, apply_lead_update, ask_storyteller_turn_with_guard,
    build_npc_epistemic_facts_with_spine, build_post_roll_action_text_with_breakthrough,
    build_turn_facts_with_spine, parse_turn_response, post_seat_asks, resolve_seat_asks,
    storyteller_turn_schema,
};
use crate::event_log::EventLog;
use crate::observe::{HostEventSink, WallClock};
use crate::playground::PlaygroundFiles;
use crate::seat::adventure::AdventureMode;
use crate::seat::talk::SavedLine;
use crate::state::AppState;
use crate::text::TextRuntime;
use crate::world::atlas::{
    PartyStaging, RoomBlueprint, RoomOccupant, RoomState, RoomZone, ScreenPosition, WorldAtlas,
};

fn build_spine_test_app() -> (tempfile::TempDir, Arc<AppState>, Arc<EventLog>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let assets = dir.path().join("assets");
    let media = assets.join("media");
    let fixtures = assets.join("fixtures");
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&media).unwrap();
    std::fs::create_dir_all(&fixtures).unwrap();
    std::fs::create_dir_all(&pkg).unwrap();
    let log = Arc::new(EventLog::default());
    let app = Arc::new(AppState::new(
        Canvas::new(KindRegistry::default()),
        HostEventSink::new(Arc::clone(&log), Arc::new(WallClock)),
        None,
        dir.path().to_path_buf(),
        PlaygroundFiles::new(assets, pkg),
    ));
    (dir, app, log)
}

fn solid_png(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for _ in 0..(width * height) {
        pixels.extend_from_slice(&rgb);
    }
    writer.write_image_data(&pixels).expect("png data");
    drop(writer);
    bytes
}

fn base_turn_json() -> serde_json::Value {
    json!({
        "narration": "Lantern light flickers across the cobblestones.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "visual_condition_updates": [],
        "location": "Wayfarer's Rest",
        "prompt_for_party": "What do you do next?",
        "suggested_actions": [
            { "label": "Inspect the lock", "line": "I inspect the iron lock closely." },
            { "label": "Question the keeper", "line": "I ask the keeper what happened." },
            { "label": "Watch the door", "line": "I keep an eye on the tavern doorway." }
        ],
        "seat_asks": [],
        "story_lead_update": null,
        "lead_update": null,
        "time_advance_minutes": 5,
        "weather_update": null,
        "active_obstacle_key": null,
        "spine_delta": null,
        "music_mood": "mystery",
        "camera_shot": "medium_ensemble",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": null,
        "magic_action": null,
        "combat_trigger": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    })
}

fn sample_loop_state() -> DmLoopState {
    DmLoopState {
        adventure_title: "Free Roam".to_owned(),
        adventure_mode: AdventureMode::FreeRoam,
        current_location: "Wayfarer's Rest".to_owned(),
        total_scenes: 1,
        scene_index: 1,
        turn_number: 42,
        turns_since_last_plate: 0,
        recent_rolls: Vec::new(),
        scene_npcs: vec![SceneNpc {
            name: "Orrin Pike".to_owned(),
            look: "gaunt potter with clay-stained sleeves".to_owned(),
            voice_gender: VoiceGender::Male,
            voice_age: VoiceAge::Elder,
        }],
        witnessed_beats: Vec::new(),
        story_leads: Vec::new(),
        last_camera_shot: Some(CameraShot::EstablishingWide),
        last_npc_speaker: None,
        last_activity_at: std::time::Instant::now(),
        last_clock_refresh_at: None,
        active_tv_speech_until: None,
        hero_visual_conditions: BTreeMap::new(),
        npc_visual_conditions: BTreeMap::new(),
        npc_voice_aliases: BTreeMap::new(),
    }
}

#[test]
fn world_clock_advances_clamps_rolls_over_days_and_maps_lighting() {
    let mut clock = WorldClock::default();
    assert_eq!(clock.day, 1);
    assert_eq!(clock.clock_display(), "07:30");
    assert_eq!(clock.period, DayPeriod::Morning);
    assert_eq!(clock.period.outdoor_battle_lighting(), "sunlight");

    // 10 minutes stays in Morning -> period_changed == false.
    assert!(!clock.advance(10, None));
    assert_eq!(clock.clock_display(), "07:40");

    // Long Rest clamp: requesting 999 minutes clamps to 480 (8 hours) -> 15:40 Afternoon.
    assert!(clock.advance(999, Some("gathering dusk stormclouds")));
    assert_eq!(clock.clock_display(), "15:40");
    assert_eq!(clock.period, DayPeriod::Afternoon);
    assert_eq!(clock.weather, "gathering dusk stormclouds");

    // Advance 480 minutes (8 hours) -> 23:40 Night, then 60 minutes -> Day 2 00:40 Midnight.
    assert!(clock.advance(MAXIMUM_TIME_ADVANCE_MINUTES, None));
    assert_eq!(clock.day, 1);
    assert_eq!(clock.clock_display(), "23:40");
    assert_eq!(clock.period, DayPeriod::Night);
    assert_eq!(clock.period.outdoor_battle_lighting(), "darkness");

    assert!(clock.advance(60, None));
    assert_eq!(clock.day, 2);
    assert_eq!(clock.clock_display(), "00:40");
    assert_eq!(clock.period, DayPeriod::Midnight);
    assert!(
        clock
            .plate_time_weather_line()
            .contains("Day 2, 00:40 (midnight)"),
        "plate cue must include day, clock, and period"
    );

    for period in DayPeriod::ALL {
        assert_eq!(DayPeriod::from_key(period.key()), Some(period));
    }
}

#[test]
fn action_chronicle_evicts_non_pinned_first_and_preserves_pinned_milestones() {
    let mut chronicle = Vec::new();
    push_action_record(
        &mut chronicle,
        ActionRecord {
            turn: 1,
            world_time: WorldTimestamp {
                day: 1,
                hour: 8,
                minute: 0,
            },
            place_id: "sewer_grate".to_owned(),
            place_name: "Market Sewer Grate".to_owned(),
            actors: vec!["Silvain".to_owned(), "Orrin Pike".to_owned()],
            summary: "Rescued Orrin Pike safely from the sewer grating.".to_owned(),
            outcome: ActionOutcome::Success,
            tags: vec![ActionTag::Rescue],
            pinned: true,
        },
    );
    for turn in 2..=(MAXIMUM_ACTION_CHRONICLE as u64 + 40) {
        push_action_record(
            &mut chronicle,
            ActionRecord {
                turn,
                world_time: WorldTimestamp {
                    day: 1,
                    hour: 9,
                    minute: (turn % 60) as u8,
                },
                place_id: "market_lane".to_owned(),
                place_name: "Market Lane".to_owned(),
                actors: vec!["Silvain".to_owned()],
                summary: format!("Routine walk past stall {turn}."),
                outcome: ActionOutcome::Travel,
                tags: vec![ActionTag::Travel],
                pinned: false,
            },
        );
    }

    assert_eq!(chronicle.len(), MAXIMUM_ACTION_CHRONICLE);
    assert!(
        chronicle
            .iter()
            .any(|record| record.turn == 1 && record.pinned),
        "pinned Turn 1 rescue must survive past 256+ turns"
    );

    let selected =
        select_relevant_actions(&chronicle, "wayfarers_rest", &["Orrin Pike".to_owned()], 14);
    assert!(
        selected.iter().any(|record| record.turn == 1),
        "meeting Orrin Pike 250+ turns later must recall Turn 1 rescue"
    );
    let turns: Vec<u64> = selected.iter().map(|record| record.turn).collect();
    let mut sorted = turns.clone();
    sorted.sort_unstable();
    assert_eq!(turns, sorted, "relevant actions must be chronological");
}

#[test]
fn anti_retcon_guard_blocks_unexplained_recapture_and_detects_dead_npc_contradiction() {
    let mut state = StorySpineState::default();
    state.characters.npcs.push(NpcCanonEntry {
        slug: "orrin_pike".to_owned(),
        name: "Orrin Pike".to_owned(),
        aliases: Vec::new(),
        role: "Town potter".to_owned(),
        status: NpcCanonStatus::Rescued,
        last_seen_place_id: "market_lane".to_owned(),
        last_seen_place_name: "Market Lane".to_owned(),
        last_seen_time: WorldTimestamp {
            day: 1,
            hour: 8,
            minute: 40,
        },
        attitude_toward_party: NpcDisposition::Allied,
        promises_or_debts: vec!["Owes party safe passage".to_owned()],
        notable_deeds: Vec::new(),
        key_fact: "Pulled safely from the sewer grating on Turn 41.".to_owned(),
        last_updated_turn: 41,
    });
    state.characters.npcs.push(NpcCanonEntry {
        slug: "bandit_vex".to_owned(),
        name: "Bandit Vex".to_owned(),
        aliases: Vec::new(),
        role: "Cutthroat".to_owned(),
        status: NpcCanonStatus::Dead,
        last_seen_place_id: "tollhouse".to_owned(),
        last_seen_place_name: "Old Tollhouse".to_owned(),
        last_seen_time: WorldTimestamp {
            day: 1,
            hour: 9,
            minute: 15,
        },
        attitude_toward_party: NpcDisposition::Hostile,
        promises_or_debts: Vec::new(),
        notable_deeds: Vec::new(),
        key_fact: "Fell during the tollhouse ambush.".to_owned(),
        last_updated_turn: 50,
    });

    let heroes = BTreeMap::from([(1, "Silvain".to_owned())]);

    // 1. Unexplained Rescued -> Captured is rejected by Anti-Retcon Guard.
    let bad_delta = CampaignSpineDelta {
        npc_updates: vec![NpcCanonUpdate {
            name: "Orrin Pike".to_owned(),
            replaces_name: None,
            role: None,
            status: NpcCanonStatus::Captured,
            last_seen_place: "Nell's Rope Stall".to_owned(),
            attitude_toward_party: NpcDisposition::Allied,
            add_promise_or_debt: None,
            add_deed: None,
            key_fact: "Locked inside a chest.".to_owned(),
            transition_reason: None,
        }],
        ..CampaignSpineDelta::default()
    };
    let report = apply_spine_turn_updates(
        &mut state,
        &bad_delta,
        73,
        "nells_stall",
        "Nell's Rope Stall",
        &heroes,
    );
    assert_eq!(state.characters.npcs[0].status, NpcCanonStatus::Rescued);
    assert_eq!(report.guarded_transitions.len(), 1);
    assert!(!report.guarded_transitions[0].accepted);

    // 2. Explicit transition_reason succeeds AND auto-pins a VillainMove record.
    let explained_delta = CampaignSpineDelta {
        npc_updates: vec![NpcCanonUpdate {
            name: "Orrin Pike".to_owned(),
            replaces_name: None,
            role: None,
            status: NpcCanonStatus::Captured,
            last_seen_place: "Clocktower Cellar".to_owned(),
            attitude_toward_party: NpcDisposition::Allied,
            add_promise_or_debt: None,
            add_deed: None,
            key_fact: "Abducted by the Lantern Broker's hounds at dusk.".to_owned(),
            transition_reason: Some("Abducted by the Lantern Broker's hounds at dusk.".to_owned()),
        }],
        hero_updates: vec![HeroLedgerUpdate {
            seat: 1,
            add_deed: Some("Tracked the Lantern Broker's hounds to the cellar.".to_owned()),
            add_promise_or_debt: None,
            add_reputation_tag: Some("Town Watch Friend".to_owned()),
        }],
        ..CampaignSpineDelta::default()
    };
    let report2 = apply_spine_turn_updates(
        &mut state,
        &explained_delta,
        74,
        "clocktower_cellar",
        "Clocktower Cellar",
        &heroes,
    );
    assert_eq!(state.characters.npcs[0].status, NpcCanonStatus::Captured);
    assert!(report2.guarded_transitions[0].accepted);
    assert!(
        state
            .action_chronicle
            .iter()
            .any(|rec| rec.pinned && rec.tags.contains(&ActionTag::VillainMove))
    );
    assert_eq!(state.characters.heroes[&1].notable_deeds.len(), 1);

    // 3. Listing a Dead NPC without transition_reason triggers contradiction detection.
    assert_eq!(
        state.detect_dead_npc_contradiction(&["Bandit Vex".to_owned()], None),
        Some("Bandit Vex")
    );
    let selected_npcs = select_relevant_npcs(&state.characters.npcs, "wayfarers_rest", &[], 12);
    assert_eq!(selected_npcs.len(), 2);
}

#[test]
fn epistemic_firewall_keeps_dm_bible_out_of_npc_facts_while_sharing_clock_and_npc_memory() {
    let mut spine = StorySpineState::default();
    spine.world_clock.hour = 18;
    spine.world_clock.minute = 15;
    spine.world_clock.period = DayPeriod::Dusk;
    spine.world_clock.weather = "crimson twilight drizzle".to_owned();
    spine.spine = CampaignSpine {
        arc_number: 1,
        campaign_title: "The Hollow Bell".to_owned(),
        genre: StoryGenre::Mystery,
        premise: "SECRET_PREMISE_NEVER_FOR_NPCS".to_owned(),
        antagonist: AntagonistProfile {
            name: "SECRET_VILLAIN_MARROW".to_owned(),
            role_or_species: "Corrupt guildmaster".to_owned(),
            goal: "SECRET_GOAL_FLOOD_THE_MINT".to_owned(),
            method: "Smuggled bell-metal seals".to_owned(),
            lair_location_hint: "Sunken Foundry".to_owned(),
            status: NpcCanonStatus::Alive,
            clock_progress: 1,
        },
        central_mystery: "SECRET_CENTRAL_MYSTERY".to_owned(),
        stakes: "SECRET_STAKES_TOWN_COLLAPSE".to_owned(),
        act_phase: ActPhase::Investigation,
        milestones: vec![CampaignMilestone {
            id: "m1".to_owned(),
            title: "SECRET_MILESTONE_FOUNDRY".to_owned(),
            situation: "Find the foundry gate".to_owned(),
            location_hint: Some("Old Docks".to_owned()),
            lead_out: "Ledger points to docks".to_owned(),
            status: MilestoneStatus::Active,
            completed_turn: None,
            completed_time: None,
        }],
        epilogue_turns: 0,
    };
    push_action_record(
        &mut spine.action_chronicle,
        ActionRecord {
            turn: 12,
            world_time: WorldTimestamp {
                day: 1,
                hour: 8,
                minute: 30,
            },
            place_id: "sewer_grate".to_owned(),
            place_name: "Market Sewer Grate".to_owned(),
            actors: vec!["Silvain".to_owned(), "Orrin Pike".to_owned()],
            summary: "Silvain pulled Orrin Pike out of the sewer.".to_owned(),
            outcome: ActionOutcome::Success,
            tags: vec![ActionTag::Rescue],
            pinned: true,
        },
    );
    push_action_record(
        &mut spine.action_chronicle,
        ActionRecord {
            turn: 18,
            world_time: WorldTimestamp {
                day: 1,
                hour: 10,
                minute: 0,
            },
            place_id: "hidden_vault".to_owned(),
            place_name: "Hidden Vault".to_owned(),
            actors: vec!["Silvain".to_owned()],
            summary: "SECRET_OTHER_ROOM_DEED_ORRIN_NEVER_SAW".to_owned(),
            outcome: ActionOutcome::Discovery,
            tags: vec![ActionTag::Discovery],
            pinned: true,
        },
    );

    // Pass-1 facts DO include the hidden DM Story Bible.
    let loop_state = sample_loop_state();
    let party = vec![PartyHeroSnapshot {
        seat: 1,
        name: "Silvain".to_owned(),
        species: "Elf".to_owned(),
        class: "Rogue".to_owned(),
        level: 1,
        hp: Some(10),
        max_hp: Some(10),
        armor_class: Some(14),
        backstory: String::new(),
        presentation: Some("woman".to_owned()),
        pronouns: "she/her".to_owned(),
        magic: None,
        ..PartyHeroSnapshot::default()
    }];
    let action = IncomingAction {
        seat: 1,
        kind: "talk",
        text: "Orrin, are you alright?".to_owned(),
        target: Some("Orrin Pike".to_owned()),
    };
    let turn_facts = build_turn_facts_with_spine(
        &loop_state,
        TurnFactsContext {
            constraints: &SessionZeroConstraints::default(),
            party: &party,
            transcript: &[SavedLine {
                speaker: None,
                text: "Lanterns sway in the rain.".to_owned(),
            }],
            action: &action,
            actor_name: "Silvain",
            atlas_context: "",
            current_room: serde_json::Value::Null,
        },
        Some(&spine),
        "wayfarers_rest",
    );
    let turn_str = turn_facts.to_string();
    assert!(turn_str.contains("SECRET_PREMISE_NEVER_FOR_NPCS"));
    assert!(turn_str.contains("SECRET_VILLAIN_MARROW"));
    assert!(turn_str.contains("18:15"));

    // Pass-2 NPC facts NEVER include ANY hidden DM bible secret or non-participated deeds!
    let npc = NpcSpeech {
        speaker: "Orrin Pike".to_owned(),
        line: "Still catching my breath.".to_owned(),
        voice_gender: VoiceGender::Male,
        voice_age: VoiceAge::Elder,
        delivery: VoiceDelivery::Weary,
        spoken_performance: None,
        emotion_shift: None,
        npc_knows: vec!["I am a potter.".to_owned()],
        addressed_npc: None,
    };
    let (npc_facts, _) = build_npc_epistemic_facts_with_spine(
        &NpcEpistemicContext {
            npc: &npc,
            current_place_id: "wayfarers_rest",
            place_name: "Wayfarer's Rest",
            room_blueprint: None,
            room_state: None,
            scene_npcs: &loop_state.scene_npcs,
            party: &party,
            witnessed_beats: &[],
            current_action_actor: "Silvain",
            current_action_kind: "talk",
            current_action_text: "Orrin, are you alright?",
            current_action_target: Some("Orrin Pike"),
        },
        Some(&spine),
    );
    let npc_str = npc_facts.to_string();
    assert!(
        npc_str.contains("18:15") && npc_str.contains("crimson twilight drizzle"),
        "Pass-2 NPC must receive public WorldClock"
    );
    assert!(
        npc_str.contains("Silvain pulled Orrin Pike out of the sewer."),
        "Pass-2 NPC must remember actions they directly participated in"
    );
    assert!(
        !npc_str.contains("SECRET_OTHER_ROOM_DEED_ORRIN_NEVER_SAW"),
        "Pass-2 NPC must NEVER see deeds from other rooms they did not participate in"
    );
    for forbidden in [
        "campaign_spine_dm_only",
        "SECRET_PREMISE_NEVER_FOR_NPCS",
        "SECRET_VILLAIN_MARROW",
        "SECRET_GOAL_FLOOD_THE_MINT",
        "SECRET_CENTRAL_MYSTERY",
        "SECRET_STAKES_TOWN_COLLAPSE",
        "SECRET_MILESTONE_FOUNDRY",
    ] {
        assert!(
            !npc_str.contains(forbidden),
            "Pass-2 NPC leaked hidden DM secret '{forbidden}': {npc_str}"
        );
    }

    let participated = select_npc_participated_actions(&spine.action_chronicle, "Orrin Pike", 3);
    assert_eq!(participated.len(), 1);
    assert_eq!(participated[0].turn, 12);
}

#[tokio::test]
async fn pacing_guard_triggers_resolve_now_world_move_and_attempt_one_retry() {
    let mut guard = PacingGuard::default();
    assert_eq!(guard.directive(1), PacingDirective::Normal);

    // Two checks on the same chest obstacle -> ResolveObstacleNow!
    guard.advance(PacingAdvance {
        current_turn: 1,
        location_changed: false,
        milestone_advanced: false,
        world_move_injected: false,
        obstacle_key: Some("nells_locked_chest"),
        rolled_check: true,
    });
    assert_eq!(guard.directive(2), PacingDirective::Normal);
    guard.advance(PacingAdvance {
        current_turn: 2,
        location_changed: false,
        milestone_advanced: false,
        world_move_injected: false,
        obstacle_key: Some("nells_locked_chest"),
        rolled_check: true,
    });
    assert_eq!(guard.directive(3), PacingDirective::ResolveObstacleNow);

    // Attempt-1 backstop rejects another roll_request on the SAME obstacle and accepts the retry!
    let (_dir, app, log) = build_spine_test_app();
    let mut stalled_turn = base_turn_json();
    stalled_turn["active_obstacle_key"] = json!("nells_locked_chest");
    stalled_turn["roll_request"] = json!({
        "seat": 1,
        "kind": "skill_check",
        "ability": "dexterity",
        "skill": "sleight_of_hand",
        "dc_or_ac": 15,
        "label": "Third check on the same chest latch",
        "target_name": null,
        "weapon_name": null,
        "damage_dice": null
    });
    let mut resolved_turn = base_turn_json();
    resolved_turn["narration"] = json!("The iron latch clicks open at last, revealing the ledger.");
    resolved_turn["active_obstacle_key"] = json!(null);
    resolved_turn["roll_request"] = json!(null);

    let calls = Arc::new(AtomicUsize::new(0));
    let scripted = Arc::new(ScriptedBackend::new(
        vec![
            TextReceipt {
                outcome: TextOutcome::Answered(stalled_turn),
                usage: None,
            },
            TextReceipt {
                outcome: TextOutcome::Answered(resolved_turn),
                usage: None,
            },
        ],
        Arc::clone(&calls),
    ));
    let runtime = Arc::new(TextRuntime::new(
        crate::text::BackendChoice::Scripted(scripted, None),
        Arc::new(|_| {}),
    ));
    app.set_text(runtime);

    let spine = StorySpineState {
        pacing: guard.clone(),
        ..StorySpineState::default()
    };
    let accepted = ask_storyteller_turn_with_guard(&app, json!({}), &[1], Some(&spine), 3)
        .await
        .expect("attempt 2 corrective retry must succeed");
    assert_eq!(accepted.roll_request, None);
    assert_eq!(accepted.active_obstacle_key, None);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(
        log.after_sequence(0, 1_000)
            .iter()
            .any(|line| line.text.contains("NARRATIVE pacing_obstacle_cap_hit")),
        "must log NARRATIVE pacing_obstacle_cap_hit on attempt 1 rejection"
    );

    // Clearing the obstacle and lingering 4 turns in one room without milestone -> InjectWorldMove!
    guard.advance(PacingAdvance {
        current_turn: 3,
        location_changed: false,
        milestone_advanced: false,
        world_move_injected: false,
        obstacle_key: None,
        rolled_check: false,
    });
    guard.advance(PacingAdvance {
        current_turn: 4,
        location_changed: false,
        milestone_advanced: false,
        world_move_injected: false,
        obstacle_key: None,
        rolled_check: false,
    });
    assert_eq!(guard.directive(5), PacingDirective::InjectWorldMove);

    let breakthrough_text =
        build_post_roll_action_text_with_breakthrough("Sleight of Hand 26 vs DC 15", true);
    assert!(breakthrough_text.contains("DECISIVE BREAKTHROUGH"));
}

#[tokio::test]
async fn macro_vs_tactical_clue_gate_filters_micro_steps_out_of_clue_board() {
    let (_dir, app, log) = build_spine_test_app();
    let mut atlas = WorldAtlas::seed_free_roam();
    let place_id = atlas.party_location.clone();
    atlas
        .install_room_blueprint(
            &place_id,
            RoomBlueprint {
                architecture: "Timber market stall".to_owned(),
                lighting: "Morning light".to_owned(),
                palette: "Weathered pine".to_owned(),
                entry_threshold: "Canvas flap".to_owned(),
                zones: vec![RoomZone {
                    id: "chest".to_owned(),
                    name: "Locked Chest".to_owned(),
                    screen_position: ScreenPosition::Center,
                    description: "Banded wooden chest".to_owned(),
                }],
                discovered_features: Vec::new(),
            },
            RoomState {
                party_staging: PartyStaging::Threshold {
                    entrance: "Canvas flap".to_owned(),
                },
                occupants: Vec::new(),
                state_changes: Vec::new(),
            },
        )
        .expect("install blueprint");
    app.narrative().set_atlas(atlas);

    let mut state = sample_loop_state();
    // 1. TacticalDetail MUST NOT pollute state.story_leads or Clue Board.
    let tactical = StoryLeadUpdate {
        scope: LeadScope::TacticalDetail,
        action: LeadAction::Add,
        lead_key: "chest_brass_peg".to_owned(),
        title: "The Brass Peg".to_owned(),
        summary: "A slack silver loop hangs from the brass peg inside the lid.".to_owned(),
    };
    assert!(!apply_lead_update(&app, &mut state, &place_id, Some(&tactical), None).await);
    assert!(
        state.story_leads.is_empty(),
        "TacticalDetail must never enter story_leads"
    );
    let room_changes = app
        .narrative()
        .atlas_snapshot()
        .and_then(|a| a.node(&place_id).and_then(|n| n.room_state.clone()))
        .map(|rs| rs.state_changes)
        .unwrap_or_default();
    assert!(
        room_changes.iter().any(|c| c.contains("The Brass Peg")),
        "TacticalDetail must be routed into current_room.state_changes"
    );
    assert!(
        log.after_sequence(0, 1_000)
            .iter()
            .any(|line| line.text.contains("NARRATIVE lead_filtered_tactical"))
    );

    // 2. MacroPlot Add, Update, and Resolve sync cleanly with Clue Board.
    let macro_add = StoryLeadUpdate {
        scope: LeadScope::MacroPlot,
        action: LeadAction::Add,
        lead_key: "missing_potter".to_owned(),
        title: "The Missing Potter".to_owned(),
        summary: "Orrin Pike vanished after inspecting a wax-sealed crate.".to_owned(),
    };
    assert!(apply_lead_update(&app, &mut state, &place_id, Some(&macro_add), None).await);
    assert_eq!(state.story_leads.len(), 1);

    let macro_update = StoryLeadUpdate {
        scope: LeadScope::MacroPlot,
        action: LeadAction::Update,
        lead_key: "missing_potter".to_owned(),
        title: "The Missing Potter".to_owned(),
        summary: "Orrin Pike was pulled safely from the sewer grating.".to_owned(),
    };
    assert!(apply_lead_update(&app, &mut state, &place_id, Some(&macro_update), None).await);
    assert_eq!(
        state.story_leads.len(),
        1,
        "updating existing MacroPlot lead must upsert in place without duplicates"
    );

    let macro_resolve = StoryLeadUpdate {
        scope: LeadScope::MacroPlot,
        action: LeadAction::Resolve,
        lead_key: "missing_potter".to_owned(),
        title: "The Missing Potter".to_owned(),
        summary: "Orrin is safe and identified the Lantern Broker's seal.".to_owned(),
    };
    assert!(apply_lead_update(&app, &mut state, &place_id, Some(&macro_resolve), None).await);
    assert!(
        state.story_leads.is_empty(),
        "resolved MacroPlot lead leaves active prompt window"
    );
    let clues = crate::seat::live_state::load_clues_state(&app);
    assert!(
        clues
            .notes
            .iter()
            .any(|n| n.id == "missing_potter" && n.worked_out),
        "resolved MacroPlot clue must stay marked worked_out = true"
    );
}

#[test]
fn per_seat_asks_tailor_by_hero_filter_self_references_and_fallback_cleanly() {
    let (_dir, app, _log) = build_spine_test_app();
    let party = vec![
        PartyHeroSnapshot {
            seat: 1,
            name: "Silvain".to_owned(),
            species: "Elf".to_owned(),
            class: "Rogue".to_owned(),
            level: 1,
            hp: Some(10),
            max_hp: Some(10),
            armor_class: Some(14),
            backstory: String::new(),
            presentation: Some("woman".to_owned()),
            pronouns: "she/her".to_owned(),
            magic: None,
            ..PartyHeroSnapshot::default()
        },
        PartyHeroSnapshot {
            seat: 2,
            name: "Adolferu".to_owned(),
            species: "Human".to_owned(),
            class: "Paladin".to_owned(),
            level: 1,
            hp: Some(12),
            max_hp: Some(12),
            armor_class: Some(16),
            backstory: String::new(),
            presentation: Some("man".to_owned()),
            pronouns: "he/him".to_owned(),
            magic: None,
            ..PartyHeroSnapshot::default()
        },
        PartyHeroSnapshot {
            seat: 3,
            name: "Lyra".to_owned(),
            species: "Elf".to_owned(),
            class: "Wizard".to_owned(),
            level: 1,
            hp: Some(8),
            max_hp: Some(8),
            armor_class: Some(12),
            backstory: String::new(),
            presentation: Some("woman".to_owned()),
            pronouns: "she/her".to_owned(),
            magic: None,
            ..PartyHeroSnapshot::default()
        },
    ];

    let mut raw = base_turn_json();
    raw["seat_asks"] = json!([
        {
            "seat": 1,
            "prompt": "Your picks rest against the tumbler. How do you spring it?",
            "suggested_actions": [
                { "label": "Slip the latch", "line": "I ease my pick beneath the tumbler." }
            ]
        },
        {
            "seat": 2,
            "prompt": "Steel is ready in your hand. How do you guard the alley?",
            "suggested_actions": [
                {
                    "label": "Leaked Silvain card",
                    "line": "I ease my pick while Adolferu holds steady."
                },
                {
                    "label": "Hold the alley",
                    "line": "I plant my shield across the alley mouth and watch for shadows."
                }
            ]
        }
    ]);
    let turn = parse_turn_response(&raw, &[1, 2, 3]).expect("valid turn with seat_asks");
    let resolved = resolve_seat_asks(&[1, 2, 3], &party, &turn, None);
    let (_ask_id, pairs) = post_seat_asks(&app, &[1, 2, 3], resolved);
    assert_eq!(pairs.len(), 3);

    let talk = app.seats().talk();
    let ask1 = talk.ask_of(1).expect("seat 1 ask");
    let ask2 = talk.ask_of(2).expect("seat 2 ask");
    let ask3 = talk.ask_of(3).expect("seat 3 fallback ask");
    assert_eq!(
        ask1.prompt,
        "Your picks rest against the tumbler. How do you spring it?"
    );
    assert_eq!(ask1.cards[0].label, "Slip the latch");
    assert_eq!(
        ask2.prompt,
        "Steel is ready in your hand. How do you guard the alley?"
    );
    assert!(
        ask2.cards
            .iter()
            .all(|card| !card.line.contains("Adolferu")),
        "self-reference hygiene must strip 3rd-person own-hero card: {:?}",
        ask2.cards
    );
    assert_eq!(ask2.cards[0].label, "Hold the alley");
    // Seat 3 was omitted -> gracefully falls back to shared prompt_for_party!
    assert_eq!(ask3.prompt, "What do you do next?");
}

#[test]
fn cast_sheet_wiring_composites_caches_and_budget_preserves_six_heroes_and_four_npcs() {
    let (dir, _app, _log) = build_spine_test_app();
    let media_dir = dir.path().join("assets").join("media");

    let mut atlas = WorldAtlas::seed_free_roam();
    let mut heroes = Vec::new();
    for i in 1..=6_u64 {
        let pic = format!("ref-hero-{i}.png");
        std::fs::write(
            media_dir.join(&pic),
            solid_png(300, 100, [(i * 35) as u8, 120, 80]),
        )
        .unwrap();
        heroes.push(SeatedHeroVisual {
            seat: Some(i),
            persona_id: format!("hero-{i}"),
            display_name: format!("HeroName{i}"),
            species: "Human".to_owned(),
            class: "Adventurer".to_owned(),
            description: format!(
                "hero-{i}-lead weathered cloak and boots {}",
                "extra prose padding ".repeat(20)
            ),
            reference_picture: Some(pic),
            visual_condition: (i == 1).then(|| "drenched in rain".to_owned()),
        });
    }
    let mut scene_npcs = Vec::new();
    let mut occupants = Vec::new();
    for j in 1..=4_u32 {
        let name = format!("Townfolk{j}");
        let pic = format!("npc-portrait-{j}.png");
        std::fs::write(
            media_dir.join(&pic),
            solid_png(120, 160, [60, (j * 50) as u8, 180]),
        )
        .unwrap();
        atlas.set_npc_portrait(&name, pic);
        scene_npcs.push(SceneNpc {
            name: name.clone(),
            look: format!("npc-{j}-look wool apron"),
            voice_gender: VoiceGender::Female,
            voice_age: VoiceAge::Adult,
        });
        occupants.push(RoomOccupant {
            name,
            look: format!("npc-{j}-look wool apron"),
            voice_gender: Some("female".to_owned()),
            voice_age: Some("adult".to_owned()),
            portrait_media: None,
            zone_id: "counter".to_owned(),
            activity: "leaning forward".to_owned(),
        });
    }

    let sources = collect_cast_reference_sources(&media_dir, Some(&atlas), &heroes, &scene_npcs);
    assert_eq!(
        sources.len(),
        10,
        "all 6 heroes + 4 portrait NPCs collected"
    );
    assert!(should_use_cast_sheet(sources.len(), 4));
    assert!(!should_use_cast_sheet(2, 4));
    assert!(!should_use_cast_sheet(3, 3));
    assert!(should_use_cast_sheet(4, 3));

    let options = CastSheetOptions {
        tile_view: SheetView::ThreeQuarter,
        background_rgb: STUDIO_MATTE_RGB,
        gutter_px: DEFAULT_GUTTER_PX,
        skip_corrupt: true,
    };
    let first = ensure_cast_contact_sheet(&media_dir, &sources, options).expect("build sheet");
    assert!(!first.cached);
    assert_eq!(first.count, 10);
    assert!(media_dir.join(&first.filename).is_file());

    let second = ensure_cast_contact_sheet(&media_dir, &sources, options).expect("cache hit");
    assert!(
        second.cached,
        "second identical cast must hit $0 disk cache"
    );
    assert_eq!(first.filename, second.filename);

    // Verify our deterministic slot tags match df_imagery::cast_sheet for N = 1..=10!
    for n in 1..=10_usize {
        let entries: Vec<CastEntry> = (0..n)
            .map(|idx| CastEntry {
                label: format!("member-{idx}"),
                role: CastRole::Hero,
                image_bytes: solid_png(64, 64, [100, 100, 100]),
            })
            .collect();
        let sheet = build_cast_sheet_with_options(&entries, &options).expect("sheet builds");
        let expected: Vec<String> = sheet.slots.iter().map(|s| s.prompt_tag()).collect();
        assert_eq!(cast_sheet_position_tags(n), expected);
    }

    // Verify PromptBudgetConfig preserves action, staging, conditions, all 6 heroes, all 4 NPCs,
    // WorldClock lighting, and House Closing under 3,400 chars!
    let tags: BTreeMap<String, String> = sources
        .iter()
        .zip(cast_sheet_position_tags(sources.len()))
        .map(|(src, tag)| (src.key.clone(), tag))
        .collect();
    let blueprint = RoomBlueprint {
        architecture: "Timber hall with stone hearth and oak beams.".to_owned(),
        lighting: "Warm oil lanterns along the rafters.".to_owned(),
        palette: "Weathered oak, slate, amber brass.".to_owned(),
        entry_threshold: "Heavy oak door".to_owned(),
        zones: vec![
            RoomZone {
                id: "empty_corner".to_owned(),
                name: "Dusty Corner".to_owned(),
                screen_position: ScreenPosition::Background,
                description: "Stacked crates and cobwebs.".to_owned(),
            },
            RoomZone {
                id: "counter".to_owned(),
                name: "Oak Counter".to_owned(),
                screen_position: ScreenPosition::Center,
                description: "Scratched service counter.".to_owned(),
            },
        ],
        discovered_features: Vec::new(),
    };
    let room_state = RoomState {
        party_staging: PartyStaging::Threshold {
            entrance: "Heavy oak door".to_owned(),
        },
        occupants,
        state_changes: vec!["Broken shutter hangs from one hinge".to_owned()],
    };
    let clock = WorldClock {
        hour: 18,
        minute: 30,
        period: DayPeriod::Dusk,
        ..WorldClock::default()
    };
    let prompt = build_room_plate_prompt_with_context(
        RoomPlatePromptInput {
            place_name: "Wayfarer's Rest",
            blueprint: &blueprint,
            room_state: &room_state,
            visual_beat: "A lantern shatters as everyone turns toward the oak counter.",
            heroes: &heroes,
            npc_conditions: &BTreeMap::new(),
            editing_base: false,
            camera_shot: CameraShot::EstablishingWide,
        },
        Some(&clock),
        Some(&tags),
    );
    assert!(
        prompt.chars().count() <= 3_400,
        "budgeted prompt exceeded 3,400 chars: {}",
        prompt.chars().count()
    );
    assert!(prompt.contains("Time & weather: Day 1, 18:30 (dusk)"));
    assert!(prompt.contains("Current action:"));
    assert!(prompt.contains("Party staging:"));
    assert!(prompt.contains("Room occupants:"));
    assert!(prompt.contains("People in the scene:"));
    assert!(prompt.contains("drenched in rain"));
    assert!(prompt.contains("[sheet top-1]"));
    assert!(prompt.ends_with("Strictly PG-13 with no explicit content."));
    for i in 1..=6 {
        assert!(
            prompt.contains(&format!("hero-{i}-lead")),
            "hero {i} must never be dropped: {prompt}"
        );
    }
    for j in 1..=4 {
        assert!(
            prompt.contains(&format!("npc-{j}-look")),
            "npc {j} must never be dropped: {prompt}"
        );
    }
}

#[tokio::test]
async fn story_spine_bootstraps_routes_storyteller_model_and_persists_atomically() {
    let (_dir, app, _log) = build_spine_test_app();
    let bootstrap_json = json!({
        "campaign_title": "The Brass Charter",
        "genre": "mystery",
        "premise": "Forged guild charters are draining Lantern Crossroads before winter.",
        "antagonist": {
            "name": "Alderman Vane",
            "role_or_species": "Human magistrate",
            "goal": "Seize the harbor tolls",
            "method": "Blackmail local artisans with forged debts",
            "lair_location_hint": "Old Customs Vault"
        },
        "central_mystery": "Who forged the brass charter stamps?",
        "stakes": "Market stalls close and families lose their homes.",
        "act_phase": "hook",
        "starting_clock": { "day": 1, "hour": 8, "minute": 0, "weather": "crisp dawn fog" },
        "milestones": [
            {
                "id": "charter_trail",
                "title": "Trace the Forged Stamp",
                "situation": "Find who engraved the fake guild seal.",
                "location_hint": "Market Lane",
                "lead_out": "Engraver points to the Customs Vault.",
                "status": "active"
            }
        ],
        "npc_canon": [
            {
                "name": "Nell Bracken",
                "role": "Rope merchant",
                "status": "alive",
                "last_seen_place": "Market Lane",
                "attitude_toward_party": "wary",
                "key_fact": "Saw a hooded courier leave a wax seal at dawn."
            }
        ],
        "initial_actions": []
    });
    let calls = Arc::new(AtomicUsize::new(0));
    let scripted = Arc::new(ScriptedBackend::new(
        vec![TextReceipt {
            outcome: TextOutcome::Answered(bootstrap_json),
            usage: None,
        }],
        calls,
    ));
    let runtime = Arc::new(TextRuntime::new(
        crate::text::BackendChoice::Scripted(scripted, None),
        Arc::new(|_| {}),
    ));

    // Verify DF_TEXT_STORYTELLER_MODEL routing override & clean fallback when unset.
    let default_route = storyteller_route_with_override(&runtime, None).expect("default route");
    let custom_route =
        storyteller_route_with_override(&runtime, Some("gpt-6.2-sol")).expect("custom route");
    assert_ne!(
        default_route.profile().as_str(),
        custom_route.profile().as_str()
    );
    assert!(custom_route.profile().as_str().contains("gpt-6.2-sol"));

    app.set_text(runtime);
    let atlas = WorldAtlas::seed_free_roam();
    let bootstrapped = bootstrap_campaign_spine(
        &app,
        &["Silvain (Elf Rogue)".to_owned()],
        &SessionZeroConstraints::default(),
        &atlas,
        None,
        1,
        None,
    )
    .await
    .expect("bootstrap succeeds");
    assert_eq!(bootstrapped.spine.campaign_title, "The Brass Charter");
    assert_eq!(bootstrapped.world_clock.clock_display(), "08:00");
    assert_eq!(bootstrapped.characters.npcs.len(), 1);

    // Atomic save -> load -> clear round-trip.
    save_story_spine(&app, &bootstrapped);
    let loaded = load_story_spine(&app).expect("loads story-spine.json");
    assert_eq!(loaded, bootstrapped);
    clear_story_spine(&app);
    assert_eq!(load_story_spine(&app), None);

    // Verify storyteller_turn_schema strict OpenAI compatibility for all new fields.
    let schema = storyteller_turn_schema();
    let required = schema["required"].as_array().expect("required array");
    let properties = schema["properties"].as_object().expect("properties object");
    assert_eq!(
        required.len(),
        properties.len(),
        "OpenAI strict JSON schema requires every top-level property in required[]"
    );
    for key in [
        "time_advance_minutes",
        "weather_update",
        "lead_update",
        "active_obstacle_key",
        "spine_delta",
        "seat_asks",
    ] {
        assert!(
            properties.contains_key(key) && required.iter().any(|item| item == key),
            "storyteller_turn_schema missing required property '{key}'"
        );
    }

    // Verify build_character_ledger_json & build_action_history_lines stay bounded & clean.
    let ledger_json = build_character_ledger_json(&bootstrapped, "market_lane", &[]);
    assert_eq!(ledger_json["npc_canon"].as_array().unwrap().len(), 1);
    let history = build_action_history_lines(&bootstrapped, "market_lane", &[]);
    assert!(history.is_empty());
}
