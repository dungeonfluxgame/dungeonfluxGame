//! End-to-end stress, isolation, persistence, latency, and continuity tests for
//! Narrative Engine v2 (`engine_v2.rs`, `df-knowledge::memory`, `df-narrative::engine`).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Instant;

use serde_json::json;

use df_ai::text::{TextOutcome, TextReceipt};
use df_ai::text_fixture::ScriptedBackend;
use df_content::persona::backfill::NarrativeGuidance;
use df_content::persona::{PersonaSecret, Sensitivity};
use df_knowledge::memory::{
    Attitude, EmotionalState, EmotionalTone, EntityKind, EntityStatus, FactDelta, FactKind,
    FactVisibility, InMemoryFactGraph, MemoryAudience, NewFact, RetrievalQuery,
    StoryMemoryStore as _, retrieve_context,
};
use df_narrative::engine::{CanonGate, DirectorProposal, NarrativeEngineConfig, StoryRuntimeState};
use df_narrative::{
    CharacterBackstory, CharacterBond, EncounterKind, PlotSteeringState, StoryEncounter,
    StoryGenre, StorySurprise, SurpriseKind,
};
use df_providers::{VoiceDelivery, VoiceExpression, has_v3_audio_tags};
use df_rules::roll::{Ability, Skill};
use df_table::canvas::Canvas;
use df_table::kind::KindRegistry;

use super::engine_v2::{
    BattleAftermathInput, BattleHeroWound, BattleNpcFate, HarvestTurnInput, HeroSnapshot,
    NarrativeV2State, Pass1ContextInput, Pass2NpcContextInput, VerifyTurnInput, WitnessedBeatInput,
    apply_battle_aftermath, build_atlas_from_forged_world, build_dynamic_world_forge_prompt,
    build_pass1_v2_facts, build_pass2_v2_npc_facts, build_safe_fallback_for_npc,
    commit_harvested_facts, compact_due_dossiers_deterministic,
    deterministic_grounded_wonder_world, entity_card_from_hero_snapshot, forge_world_with_route,
    harvest_turn_canon_with_route, infer_character_scene_id, parse_forged_world_output,
    record_v2_witnessed_beat, resolve_narration_tts_expression, resolve_npc_tts_expression,
    sanitize_narration_for_npc, seed_v2_from_plotted_story, story_scene_atlas_id,
    sync_schedule_moves_to_atlas, verify_turn_semantics_with_route,
};
use super::story_spine::storyteller_route_with_override;
use super::turn_loop::{
    StorytellerTurn, TurnRollKind, TurnRollRequest, apply_spatial_update_resilient,
    ask_storyteller_turn_with_guard, sanitize_post_roll_turn,
};
use super::{MusicMood, SessionZeroConstraints, atlas_from_story};
use crate::battle_session::{BattleSummary, HeroBattleHp, finish_battle};
use crate::creation::narrative_magic::NarrativeMagicAction;
use crate::event_log::EventLog;
use crate::observe::{HostEventSink, WallClock};
use crate::persona::story::{
    Story, StoryBeat, StoryCharacter, StoryEvidence, StoryMove, StoryScene, story_path, write_story,
};
use crate::persona::story_way::{StoryWay, WayStage};
use crate::playground::PlaygroundFiles;
use crate::seat::adventure::AdventureMode;
use crate::seat::live_state::{LiveSessionCheckpoint, load_checkpoint, save_checkpoint};
use crate::seat::saves::{RunnerResumeState, capture_live, restore_live};
use crate::state::AppState;
use crate::text::TextRuntime;
use crate::world::atlas::{
    CompassDir, DiscoveryState, EdgeKind, EdgeState, PlaceDiscovery, PlaceKind, PlaceMutation,
    PlaceScale, SpatialUpdate, WorldAtlas,
};

fn build_v2_test_app() -> (tempfile::TempDir, Arc<AppState>, Arc<EventLog>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let assets = dir.path().join("assets");
    let media = assets.join("media");
    let fixtures = assets.join("fixtures");
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&media).expect("create media dir");
    std::fs::create_dir_all(&fixtures).expect("create fixtures dir");
    std::fs::create_dir_all(&pkg).expect("create pkg dir");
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

fn scripted_runtime(answers: Vec<serde_json::Value>) -> Arc<TextRuntime> {
    let receipts: Vec<TextReceipt> = answers
        .into_iter()
        .map(|value| TextReceipt {
            outcome: TextOutcome::Answered(value),
            usage: None,
        })
        .collect();
    let backend = Arc::new(ScriptedBackend::new(
        receipts,
        Arc::new(AtomicUsize::new(0)),
    ));
    Arc::new(TextRuntime::new(
        crate::text::BackendChoice::Scripted(backend, None),
        Arc::new(|_| {}),
    ))
}

fn sample_heroes() -> Vec<HeroSnapshot> {
    vec![
        HeroSnapshot {
            seat: 1,
            id: "hero:1".to_owned(),
            name: "Kaelen".to_owned(),
            species: "Human".to_owned(),
            class: "Rogue".to_owned(),
            level: 3,
            hp: Some(24),
            max_hp: Some(24),
            armor_class: Some(15),
            ability_modifiers: BTreeMap::from([("DEX".to_owned(), 3), ("WIS".to_owned(), 1)]),
            proficient_skills: vec!["Stealth (+5)".to_owned(), "Perception (+3)".to_owned()],
            inventory: vec!["Thieves' Tools".to_owned(), "Storm Lantern".to_owned()],
            coins_gp: Some(45),
            backstory: "Former harbor courier searching for a stolen charter seal.".to_owned(),
            visual_condition: None,
        },
        HeroSnapshot {
            seat: 2,
            id: "hero:2".to_owned(),
            name: "Sera".to_owned(),
            species: "Elf".to_owned(),
            class: "Cleric".to_owned(),
            level: 3,
            hp: Some(22),
            max_hp: Some(22),
            armor_class: Some(16),
            ability_modifiers: BTreeMap::from([("WIS".to_owned(), 3), ("CON".to_owned(), 2)]),
            proficient_skills: vec!["Insight (+5)".to_owned(), "Medicine (+5)".to_owned()],
            inventory: vec!["Silver Lantern Holy Symbol".to_owned()],
            coins_gp: Some(30),
            backstory: "Keeper of lantern wards sworn to protect coastal towns.".to_owned(),
            visual_condition: None,
        },
    ]
}

fn sample_turn_json(narration: &str, speaker_npc: Option<&str>) -> serde_json::Value {
    let (scene_npcs, npc_speech) = match speaker_npc {
        Some(name) => (
            json!([{
                "name": name,
                "role": "harbor contact",
                "look": "salt-stained cloak",
                "attitude": "guarded",
                "voice_gender": "male",
                "voice_age": "adult"
            }]),
            json!({
                "speaker": name,
                "line": "Keep your voice down near the piers.",
                "voice_gender": "male",
                "voice_age": "adult",
                "delivery": "urgent",
                "npc_knows": [],
                "addressed_npc": null
            }),
        ),
        None => (json!([]), json!(null)),
    };
    json!({
        "narration": narration,
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": npc_speech,
        "scene_npcs": scene_npcs,
        "visual_condition_updates": [],
        "location": "Salt-Rib Pier",
        "prompt_for_party": "What do you do next?",
        "suggested_actions": [
            { "label": "Inspect pier", "line": "I inspect the pier pilings." },
            { "label": "Ask Orrin", "line": "I question Orrin about the tide." },
            { "label": "Move inland", "line": "I head toward the taphouse." }
        ],
        "seat_asks": [],
        "story_lead_update": null,
        "lead_update": null,
        "time_advance_minutes": 5,
        "weather_update": null,
        "active_obstacle_key": null,
        "spine_delta": null,
        "fact_deltas": [],
        "clock_deltas": [],
        "npc_beat_intent": null,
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

fn sample_plotted_story() -> Story {
    Story {
        genre: StoryGenre::Mystery,
        title: "The Sunken Bell of Ashfen".to_owned(),
        hook: "A drowned lighthouse bell rang at midnight and left wet bootprints up the cliff."
            .to_owned(),
        truth: "Harbor master Vane sabotaged the reef lantern to salvage a royal courier chest."
            .to_owned(),
        culprit: "Harbor Master Vane".to_owned(),
        motive: "Vane needs the royal debt writs inside the chest destroyed before audit."
            .to_owned(),
        closing_questions: vec![
            "Will the party expose Vane before the harbor council or strike a deal?".to_owned(),
            "Who will restore the Reef Lantern before the autumn squalls?".to_owned(),
        ],
        scenes: vec![
            StoryScene {
                id: "fog_wharf".to_owned(),
                place: "Fog Wharf".to_owned(),
                dressing: vec![
                    "Coiled hemp hawser slick with kelp".to_owned(),
                    "Copper storm lantern spitting green sparks".to_owned(),
                ],
                danger: "Loose rotting planks over a swift riptide.".to_owned(),
                music: "foggy harbor strings".to_owned(),
            },
            StoryScene {
                id: "salt_countinghouse".to_owned(),
                place: "The Salt Countinghouse".to_owned(),
                dressing: vec![
                    "Brass scales tilted by salt crust".to_owned(),
                    "Iron strongbox chained to the oak counter".to_owned(),
                ],
                danger: "Hired dock watchmen patrol the courtyard.".to_owned(),
                music: "tense chamber ticking".to_owned(),
            },
            StoryScene {
                id: "reef_lantern_tower".to_owned(),
                place: "Reef Lantern Tower".to_owned(),
                dressing: vec![
                    "Shattered fresnel lens glass".to_owned(),
                    "Winch rope frayed by a serrated blade".to_owned(),
                ],
                danger: "Rising tide floods the stairwell within minutes.".to_owned(),
                music: "storm surge brass".to_owned(),
            },
        ],
        characters: vec![
            StoryCharacter {
                id: "dora_bell".to_owned(),
                name: "Dora Bell".to_owned(),
                new: true,
                part: "witness".to_owned(),
                role: "Net-mender at Fog Wharf".to_owned(),
                look: "Cropped white hair, patched sailcloth vest, brass netting needle".to_owned(),
                guidance: NarrativeGuidance {
                    tone: Some("Warm gravelly cadence".to_owned()),
                    note: Some("Watches strangers closely before sharing what she saw.".to_owned()),
                    must_establish: vec![
                        "Heard the drowned bell ring three minutes after the lantern went dark."
                            .to_owned(),
                    ],
                    ..NarrativeGuidance::default()
                },
                backstory: CharacterBackstory {
                    history: "Lost her fishing smack on the reef ten winters ago.".to_owned(),
                    interests: vec!["knotwork".to_owned()],
                    values: vec!["protecting harbor fishers".to_owned()],
                    sore_spots: vec!["reckless magistrates".to_owned()],
                },
                secrets: vec![PersonaSecret {
                    id: "saw_vane_skiff".to_owned(),
                    text: "Saw Vane's skiff leave the wharf before the bell rang.".to_owned(),
                    sensitivity: Sensitivity::default(),
                    reveal_conditions: vec![
                        "Promise to protect her grandson from Vane's bailiffs.".to_owned(),
                    ],
                    known_by: vec!["dora_bell".to_owned()],
                }],
            },
            StoryCharacter {
                id: "harbor_master_vane".to_owned(),
                name: "Harbor Master Vane".to_owned(),
                new: true,
                part: "antagonist".to_owned(),
                role: "Chief magistrate of The Salt Countinghouse".to_owned(),
                look: "Immaculate charcoal wool coat, silver ledger key on his lapel".to_owned(),
                guidance: NarrativeGuidance {
                    tone: Some("Measured bureaucratic chill".to_owned()),
                    note: Some(
                        "Deflects blame onto Keeper Sol unless cornered with proof.".to_owned(),
                    ),
                    ..NarrativeGuidance::default()
                },
                backstory: CharacterBackstory {
                    history: "Mortgaged the harbor treasury to cover private shipping losses."
                        .to_owned(),
                    interests: vec!["rare ink".to_owned()],
                    values: vec!["reputation above all".to_owned()],
                    sore_spots: vec!["royal audits".to_owned()],
                },
                secrets: vec![PersonaSecret {
                    id: "shuttered_lantern".to_owned(),
                    text: "Ordered the reef lantern shuttered at high tide.".to_owned(),
                    sensitivity: Sensitivity::default(),
                    reveal_conditions: vec![
                        "Confront him with the altered oil ledger and courier seal.".to_owned(),
                    ],
                    known_by: vec!["harbor_master_vane".to_owned()],
                }],
            },
            StoryCharacter {
                id: "clerk_pem".to_owned(),
                name: "Clerk Pem".to_owned(),
                new: true,
                part: "informant".to_owned(),
                role: "Junior bookkeeper in The Salt Countinghouse".to_owned(),
                look: "Ink-stained cuffs and wire spectacles".to_owned(),
                guidance: NarrativeGuidance {
                    tone: Some("Nervous whisper".to_owned()),
                    note: Some("Glances anxiously at Vane's office door.".to_owned()),
                    ..NarrativeGuidance::default()
                },
                backstory: CharacterBackstory {
                    history: "Copied the real oil receipts before Vane burned the page.".to_owned(),
                    interests: vec!["calligraphy".to_owned()],
                    values: vec!["honest ledgers".to_owned()],
                    sore_spots: vec!["eviction threats".to_owned()],
                },
                secrets: vec![PersonaSecret {
                    id: "hidden_tally".to_owned(),
                    text: "Hid a carbon copy of the oil tally inside the salt barrel.".to_owned(),
                    sensitivity: Sensitivity::default(),
                    reveal_conditions: vec!["Speak to Pem out of Vane's earshot.".to_owned()],
                    known_by: vec!["clerk_pem".to_owned()],
                }],
            },
            StoryCharacter {
                id: "keeper_sol".to_owned(),
                name: "Keeper Sol".to_owned(),
                new: true,
                part: "accused".to_owned(),
                role: "Wounded beacon keeper at Reef Lantern Tower".to_owned(),
                look: "Bandaged forehead, soot-streaked oilskin".to_owned(),
                guidance: NarrativeGuidance {
                    tone: Some("Raspy and defiant".to_owned()),
                    note: Some("Refuses to abandon the tower until the lamp is relit.".to_owned()),
                    ..NarrativeGuidance::default()
                },
                backstory: CharacterBackstory {
                    history:
                        "Kept the reef beacon burning for twenty years without a single wreck."
                            .to_owned(),
                    interests: vec!["brass optics".to_owned()],
                    values: vec!["never letting ships run dark".to_owned()],
                    sore_spots: vec!["being framed for negligence".to_owned()],
                },
                secrets: vec![PersonaSecret {
                    id: "charcoal_sleeve".to_owned(),
                    text: "Cut a strip from his attacker's charcoal wool sleeve.".to_owned(),
                    sensitivity: Sensitivity::default(),
                    reveal_conditions: vec!["Tend his wound or show him Dora's token.".to_owned()],
                    known_by: vec!["keeper_sol".to_owned()],
                }],
            },
        ],
        bonds: vec![
            CharacterBond {
                from: "dora_bell".to_owned(),
                to: "keeper_sol".to_owned(),
                kind: "old_friends".to_owned(),
                history: "Sol pulled Dora from the shoals after the winter wreck.".to_owned(),
                public: true,
            },
            CharacterBond {
                from: "clerk_pem".to_owned(),
                to: "harbor_master_vane".to_owned(),
                kind: "debtor".to_owned(),
                history: "Vane holds the lease on Pem's family cottage.".to_owned(),
                public: false,
            },
        ],
        evidence: vec![
            StoryEvidence {
                id: "ev_oil_ledger".to_owned(),
                what: "Altered oil ledger showing zero lamp fuel issued on the wreck night."
                    .to_owned(),
                planted_by: "harbor_master_vane".to_owned(),
                flaw: "Fresh blue ink over dried iron-gall entries.".to_owned(),
                up_close: "A faint smudge on the third column still gleams wet.".to_owned(),
                needs: vec![],
            },
            StoryEvidence {
                id: "ev_courier_seal".to_owned(),
                what: "Waterlogged royal courier wax seal pried from the debt chest.".to_owned(),
                planted_by: "harbor_master_vane".to_owned(),
                flaw: "Stamped with Vane's private countinghouse notch.".to_owned(),
                up_close: "Two tiny chisel marks match a silver ledger key.".to_owned(),
                needs: vec!["ev_oil_ledger".to_owned()],
            },
        ],
        beats: vec![
            StoryBeat {
                id: "b1".to_owned(),
                scene: "fog_wharf".to_owned(),
                happens: "Dora warns the party about the midnight bell.".to_owned(),
                turns_on: "Learning where the skiff launched.".to_owned(),
                leads: "dora_bell".to_owned(),
                moves: vec![StoryMove {
                    speaker: "dora_bell".to_owned(),
                    to: "room".to_owned(),
                    goal: "Warn the newcomers about the midnight bell.".to_owned(),
                }],
                exhibits: vec![],
            },
            StoryBeat {
                id: "b2".to_owned(),
                scene: "salt_countinghouse".to_owned(),
                happens: "Vane defends his records while Pem hides behind the inkstand.".to_owned(),
                turns_on: "Spotting the forged oil ledger.".to_owned(),
                leads: "harbor_master_vane".to_owned(),
                moves: vec![
                    StoryMove {
                        speaker: "harbor_master_vane".to_owned(),
                        to: "room".to_owned(),
                        goal: "Blame the beacon failure on Keeper Sol.".to_owned(),
                    },
                    StoryMove {
                        speaker: "clerk_pem".to_owned(),
                        to: "room".to_owned(),
                        goal: "Glance nervously toward the salt barrel.".to_owned(),
                    },
                ],
                exhibits: vec!["ev_oil_ledger".to_owned()],
            },
            StoryBeat {
                id: "b3".to_owned(),
                scene: "reef_lantern_tower".to_owned(),
                happens: "Keeper Sol holds the dark gallery while tidewater rises.".to_owned(),
                turns_on: "Matching the cut sleeve and courier seal.".to_owned(),
                leads: "keeper_sol".to_owned(),
                moves: vec![StoryMove {
                    speaker: "keeper_sol".to_owned(),
                    to: "room".to_owned(),
                    goal: "Demand proof the newcomers do not work for Vane.".to_owned(),
                }],
                exhibits: vec!["ev_courier_seal".to_owned()],
            },
        ],
        encounters: vec![StoryEncounter {
            id: "enc_tower_stair".to_owned(),
            where_id: "reef_lantern_tower".to_owned(),
            kind: EncounterKind::Ambush,
            setup: "Vane's hired salvage thugs ambush the party on the flooded stair.".to_owned(),
            stakes: "If they seize the courier chest, the debt writs burn.".to_owned(),
            trigger: "Party enters the lower lantern gallery.".to_owned(),
            escalation: "Rising tide cuts off the cliff switchback.".to_owned(),
            resolution_paths: vec![
                "Fight on the narrow stair".to_owned(),
                "Flood the lower gate to trap them".to_owned(),
            ],
            participants: vec!["keeper_sol".to_owned()],
            battle_preset: Some("bandit_captain".to_owned()),
        }],
        surprises: vec![StorySurprise {
            id: "surp_cutter_signal".to_owned(),
            kind: SurpriseKind::Twist,
            setup_scene: "fog_wharf".to_owned(),
            foreshadowing: "A green flare lantern hangs unlit at the bow of Vane's barge."
                .to_owned(),
            reveal_scene: "reef_lantern_tower".to_owned(),
            trigger_condition: "Party confronts Vane with the oil ledger".to_owned(),
            truth_shift: "The drowned bell tolls again as Vane's barge signals an armed cutter."
                .to_owned(),
            affected_characters: vec!["harbor_master_vane".to_owned()],
        }],
        ways: vec![StoryWay {
            from: "fog_wharf".to_owned(),
            to: "reef_lantern_tower".to_owned(),
            stages: vec![
                WayStage {
                    id: "stage_kelp_arch".to_owned(),
                    sight: "Kelp Arch: tide-carved tunnel echoing with dripping seawater."
                        .to_owned(),
                    worth_a_look: Some("Carved mariner warning rune beside Kelp Arch".to_owned()),
                    plate: None,
                },
                WayStage {
                    id: "stage_bell_bridge".to_owned(),
                    sight: "Bell-Rope Bridge: suspended cedar planks swaying over foaming rocks."
                        .to_owned(),
                    worth_a_look: Some(
                        "Broken bronze bell-clapper wedged in Bell-Rope Bridge post".to_owned(),
                    ),
                    plate: None,
                },
            ],
        }],
        items: Vec::new(),
        narration: Vec::new(),
        struck: Vec::new(),
        served: Vec::new(),
        revealable: None,
        findings: Default::default(),
        phase: None,
        company: Default::default(),
        steering: PlotSteeringState::default(),
        world_experience: Default::default(),
    }
}

#[tokio::test]
async fn fifty_turn_stress_zero_amnesia_isolation_gate_and_sub_2ms_latency() {
    let (_dir, app, _log) = build_v2_test_app();
    let config = NarrativeEngineConfig::default().sanitized();
    let constraints = SessionZeroConstraints::default();
    let heroes = sample_heroes();
    let forged = deterministic_grounded_wonder_world(None, &heroes, &config, None);
    let mut atlas = build_atlas_from_forged_world(&forged);

    let mut v2 = NarrativeV2State::load_or_new_with_config(app.seats().directory(), config.clone())
        .expect("init v2 state");
    let mut graph = InMemoryFactGraph::default();
    let runtime = StoryRuntimeState::from_forged_world(
        forged.blueprint.clone(),
        forged.opening_place_id.clone(),
        &mut graph,
        0,
    );
    v2.replace_state(runtime, graph)
        .expect("seed v2 state from forged world");
    v2.save_all().expect("save seeded v2");

    // Verify rich world preconditions: 3 historical eras, 3 factions, 2 Fronts, 6 NPCs, 5 places.
    assert_eq!(v2.runtime.charter.history.len(), 3);
    assert_eq!(v2.runtime.factions.len(), 3);
    assert_eq!(v2.runtime.fronts.len(), 2);
    assert_eq!(atlas.active_region().expect("region").nodes.len(), 5);
    let npc_count = v2
        .graph()
        .entities()
        .filter(|e| e.kind == EntityKind::Npc)
        .count();
    assert_eq!(npc_count, 6);

    let place_ids = [
        "salt_rib_pier",
        "blue_wick_taphouse",
        "marrow_guildhall",
        "tide_bell_spire",
        "sunken_ribs_cistern",
    ];

    let harvest_answer = json!({
        "facts": [{
            "kind": "trade_or_price",
            "text": "Orrin Pike charges 4 silver pieces for a midnight skiff ferry across the outer shoals.",
            "subject_id": "npc:orrin_pike",
            "salience": 4
        }]
    });
    // Two attempts trying to resurrect dead NPC Vesper Kane on Turn 11!
    let resurrect_attempt_1 = sample_turn_json(
        "Vesper Kane strides out of the alley grinning with a waxed tally rod.",
        Some("Vesper Kane"),
    );
    let resurrect_attempt_2 = sample_turn_json(
        "Vesper Kane leans against the bar and demands his silver.",
        Some("Vesper Kane"),
    );
    let runtime_text = scripted_runtime(vec![
        harvest_answer,
        resurrect_attempt_1,
        resurrect_attempt_2,
    ]);
    app.set_text(Arc::clone(&runtime_text));
    let route = storyteller_route_with_override(&runtime_text, None).expect("scripted route");

    let private_secret_phrase = "crimson-wax vault key hidden under the hearthstone";

    for turn in 1..=50_u32 {
        let turn_seq = u64::from(turn);
        let place_id = place_ids[((turn - 1) as usize) % place_ids.len()];
        atlas.party_location = place_id.to_owned();
        v2.runtime.current_place_id = place_id.to_owned();
        v2.runtime.current_turn = turn;
        let world_min = v2.runtime.world_clock.total_minutes();

        match turn {
            2 => {
                v2.memory
                    .apply_delta(FactDelta::AssertFact(NewFact {
                        id: None,
                        kind: FactKind::Promise,
                        text: "Kaelen swore an oath to Orrin Pike to recover the stolen Factor \
                               debt ledger before solstice."
                            .to_owned(),
                        subject_id: "npc:orrin_pike".to_owned(),
                        related_ids: vec!["faction:salt_debt_factors".to_owned()],
                        place_id: Some(place_id.to_owned()),
                        witness_ids: vec!["npc:orrin_pike".to_owned()],
                        visibility: FactVisibility::Party,
                        salience: 5,
                        valid_from_world_min: world_min,
                        created_turn: turn,
                        source_turn_seq: turn_seq,
                        reveal_conditions: None,
                        embedding: None,
                    }))
                    .expect("assert turn 2 promise");
            }
            3 => {
                v2.memory
                    .apply_delta(FactDelta::AssertFact(NewFact {
                        id: None,
                        kind: FactKind::Lore,
                        text: "Tamsin confirmed the cistern fissures follow the First Beaching \
                               rib fractures from The Fall of the Salt-Bone Leviathan."
                            .to_owned(),
                        subject_id: "history:leviathan_fall".to_owned(),
                        related_ids: vec![
                            "sunken_ribs_cistern".to_owned(),
                            "faction:marrow_tappers".to_owned(),
                        ],
                        place_id: Some(place_id.to_owned()),
                        witness_ids: vec!["npc:tamsin_reed".to_owned()],
                        visibility: FactVisibility::Public,
                        salience: 4,
                        valid_from_world_min: world_min,
                        created_turn: turn,
                        source_turn_seq: turn_seq,
                        reveal_conditions: None,
                        embedding: None,
                    }))
                    .expect("assert turn 3 history link");
            }
            4 => {
                let harvested = harvest_turn_canon_with_route(
                    &route,
                    &HarvestTurnInput {
                        turn,
                        turn_seq,
                        world_min,
                        place_id: "salt_rib_pier".to_owned(),
                        present_entity_ids: vec!["npc:orrin_pike".to_owned()],
                        narration: "Orrin taps his lantern pole and names a midnight ferry price \
                                    of 4 silver pieces."
                            .to_owned(),
                        npc_speaker: Some("Orrin Pike".to_owned()),
                        npc_line: Some(
                            "Four silver pieces for a midnight skiff past the shoals.".to_owned(),
                        ),
                        already_logged_facts: Vec::new(),
                        is_private: false,
                    },
                )
                .await
                .expect("harvest turn canon");
                assert_eq!(harvested.len(), 1, "harvester must extract ferry price");
                let committed = commit_harvested_facts(&mut v2, Some(&mut atlas), harvested)
                    .expect("commit harvested facts");
                assert_eq!(committed.len(), 1, "harvested ferry price must commit");
            }
            5 => {
                // Lock a RoomBlueprint on the cistern and append the discovered trapdoor!
                let _ = atlas.install_room_blueprint(
                    "sunken_ribs_cistern",
                    crate::world::atlas::RoomBlueprint {
                        architecture: "Tidal stone cistern beneath calcified leviathan ribs."
                            .to_owned(),
                        lighting: "Pale-blue marrow lantern glow over black water.".to_owned(),
                        palette: "slate grey, sea-salt white, pale blue".to_owned(),
                        entry_threshold: "Iron service ladder at the upper hatch.".to_owned(),
                        zones: vec![crate::world::atlas::RoomZone {
                            id: "valve_platform".to_owned(),
                            name: "Valve Four Platform".to_owned(),
                            screen_position: crate::world::atlas::ScreenPosition::Center,
                            description: "Slick brass pipe grating above the brine sump."
                                .to_owned(),
                        }],
                        discovered_features: Vec::new(),
                    },
                    crate::world::atlas::RoomState {
                        party_staging: crate::world::atlas::PartyStaging::Threshold {
                            entrance: "Iron service ladder".to_owned(),
                        },
                        occupants: Vec::new(),
                        state_changes: Vec::new(),
                    },
                );
                let trapdoor =
                    "Hidden iron trapdoor bolted beneath the cistern brine grate".to_owned();
                assert!(atlas.append_room_feature("sunken_ribs_cistern", trapdoor.clone()));
                v2.memory
                    .apply_delta(FactDelta::AssertFact(NewFact {
                        id: None,
                        kind: FactKind::RoomFeature,
                        text: trapdoor,
                        subject_id: "sunken_ribs_cistern".to_owned(),
                        related_ids: Vec::new(),
                        place_id: Some("sunken_ribs_cistern".to_owned()),
                        witness_ids: Vec::new(),
                        visibility: FactVisibility::Public,
                        salience: 5,
                        valid_from_world_min: world_min,
                        created_turn: turn,
                        source_turn_seq: turn_seq,
                        reveal_conditions: None,
                        embedding: None,
                    }))
                    .expect("assert turn 5 trapdoor");
            }
            8 => {
                let tick = v2
                    .with_graph_and_runtime_mut(|rt, g| {
                        rt.apply_clock_delta("clock:cistern_pressure", 3, g, turn_seq);
                        rt.tick_world_time(480, None, g, &config, turn_seq)
                    })
                    .expect("tick 8-hour rest");
                sync_schedule_moves_to_atlas(&mut atlas, v2.graph(), &tick.moved_npcs);
                assert!(
                    !tick.moved_npcs.is_empty(),
                    "8-hour rest must trigger off-screen NPC schedule moves"
                );
                assert!(
                    !tick.fired_portents.is_empty(),
                    "8-hour rest must fire at least one Front Grim Portent"
                );
            }
            10 => {
                v2.memory
                    .apply_delta(FactDelta::SetEntityStatus {
                        entity_id: "npc:vesper_kane".to_owned(),
                        status: EntityStatus::Dead,
                        reason: "Slain during the pier ambush on turn 10".to_owned(),
                        turn,
                        world_min,
                    })
                    .expect("mark Vesper Kane dead");
                v2.save_all().expect("save v2 after death");
                app.narrative().reload_v2(&app);
                app.narrative().set_atlas(atlas.clone());
            }
            11 => {
                let result = ask_storyteller_turn_with_guard(
                    &app,
                    json!({ "turn": 11, "location": "Salt-Rib Pier" }),
                    &[1],
                    None,
                    11,
                )
                .await;
                assert!(
                    result.is_err(),
                    "CanonGate must fail-closed on BOTH Attempt 1 and Attempt 2 for dead NPC"
                );
            }
            15 => {
                let text = format!("Mira, we hid the {private_secret_phrase}.");
                let witnesses = vec!["npc:mira_glass".to_owned()];
                record_v2_witnessed_beat(
                    &mut v2,
                    &WitnessedBeatInput {
                        place_id: "blue_wick_taphouse",
                        turn,
                        turn_seq,
                        speaker_id: "hero:1",
                        speaker_name: "Kaelen",
                        text: &text,
                        present_entity_ids: &witnesses,
                    },
                );
            }
            16 => {
                let (corvus_pass2, _pack) = build_pass2_v2_npc_facts(
                    &v2,
                    &Pass2NpcContextInput {
                        speaker_id_or_name: "npc:corvus_hale",
                        place_id: "blue_wick_taphouse",
                        place_name: "The Blue-Wick Taphouse",
                        pass1_narration: "Warden Corvus pushes open the tavern door. (DC 15 \
                                          Perception check rolled 18, +4 modifier succeeds.)",
                        beat_intent: None,
                        room_blueprint: None,
                        room_state: None,
                        current_action_actor: "Kaelen",
                        current_action_kind: "talk",
                        current_action_text: "Warden, did you hear what we discussed before you arrived?",
                        extra_legitimate_knowledge: &[],
                    },
                );
                let serialized = serde_json::to_string(&corvus_pass2).expect("serialize pass2");
                assert!(
                    !serialized.contains(private_secret_phrase),
                    "late-arriving NPC must NOT see prior private room beat: {serialized}"
                );
                assert!(
                    !serialized.contains("DC 15"),
                    "Pass 2 narration must strip raw DC/roll mechanics: {serialized}"
                );
                assert!(
                    !serialized.contains("Cistern Valve Four"),
                    "Pass 2 must NOT leak another NPC's DmOnly/private secret: {serialized}"
                );
            }
            18 => {
                let omniscient_pass1 = "Secretly, Vane poisoned the cistern while the DM notes \
                                        the trap DC is 18.";
                let fallback = build_safe_fallback_for_npc(v2.graph(), "Mira Glass", "guarded");
                assert!(!fallback.trim().is_empty());
                assert!(
                    !fallback.contains("Vane")
                        && !fallback.contains("DC")
                        && !fallback.contains("poisoned"),
                    "safe fallback must never leak Pass 1 omniscient text: {fallback}"
                );
                let sanitized = sanitize_narration_for_npc(omniscient_pass1);
                assert!(!sanitized.contains("DC 18"));
            }
            20 => {
                let mut turn_obj = StorytellerTurn {
                    narration:
                        "Sera channels healing radiance as the party steps into the guildhall."
                            .to_owned(),
                    narration_delivery: None,
                    narration_performance: None,
                    speaker: "Storyteller".to_owned(),
                    speaker_kind: super::turn_loop::SpeakerKind::Storyteller,
                    npc_speech: None,
                    scene_npcs: Vec::new(),
                    visual_condition_updates: Vec::new(),
                    location: "Marrow Guildhall".to_owned(),
                    prompt_for_party: "What next?".to_owned(),
                    suggested_actions: Vec::new(),
                    seat_asks: Vec::new(),
                    story_lead_update: None,
                    lead_update: None,
                    time_advance_minutes: 5,
                    weather_update: None,
                    active_obstacle_key: None,
                    spine_delta: None,
                    fact_deltas: Vec::new(),
                    clock_deltas: Vec::new(),
                    npc_beat_intent: None,
                    music_mood: MusicMood::Exploration,
                    camera_shot: super::scene_plate::CameraShot::MediumEnsemble,
                    render_scene_plate: false,
                    scene_visual_prompt: String::new(),
                    roll_request: Some(TurnRollRequest {
                        seat: 1,
                        kind: TurnRollKind::SkillCheck,
                        ability: Ability::Wisdom,
                        skill: Some(Skill::Perception),
                        dc_or_ac: 14,
                        label: "Should be stripped".to_owned(),
                        target_name: None,
                        weapon_name: None,
                        damage_dice: None,
                    }),
                    magic_action: Some(NarrativeMagicAction::CastSpell {
                        caster_seat: 2,
                        target_seat: Some(1),
                        spell_id: "cure-wounds".to_owned(),
                        slot_level: 1,
                        as_ritual: false,
                        healing_dice: Some("1d8".to_owned()),
                    }),
                    inventory_changes: Vec::new(),
                    combat_trigger: None,
                    spatial_update: SpatialUpdate::MoveToKnown {
                        place_id: "marrow_guildhall".to_owned(),
                        edge_id: None,
                    },
                    discoveries: Vec::new(),
                    place_mutations: Vec::new(),
                    arrival_mode: super::turn_loop::ArrivalMode::None,
                    room_blueprint: None,
                    room_state_delta: None,
                };
                turn_obj = sanitize_post_roll_turn(turn_obj);
                assert!(turn_obj.roll_request.is_none());
                assert!(turn_obj.magic_action.is_some());
                assert!(matches!(
                    turn_obj.spatial_update,
                    SpatialUpdate::MoveToKnown { .. }
                ));
            }
            _ => {
                let beat_text = format!("Turn {turn}: surveyed {place_id} and spoke with locals.");
                let witnesses = vec!["npc:orrin_pike".to_owned()];
                record_v2_witnessed_beat(
                    &mut v2,
                    &WitnessedBeatInput {
                        place_id,
                        turn,
                        turn_seq,
                        speaker_id: "hero:1",
                        speaker_name: "Kaelen",
                        text: &beat_text,
                        present_entity_ids: &witnesses,
                    },
                );
                v2.memory
                    .apply_delta(FactDelta::AssertFact(NewFact {
                        id: None,
                        kind: FactKind::Event,
                        text: format!(
                            "Turn {turn}: Party patrolled {place_id} and checked harbor rumors."
                        ),
                        subject_id: "npc:orrin_pike".to_owned(),
                        related_ids: vec![place_id.to_owned()],
                        place_id: Some(place_id.to_owned()),
                        witness_ids: vec!["npc:orrin_pike".to_owned()],
                        visibility: FactVisibility::Public,
                        salience: 2,
                        valid_from_world_min: world_min,
                        created_turn: turn,
                        source_turn_seq: turn_seq,
                        reveal_conditions: None,
                        embedding: None,
                    }))
                    .expect("record routine turn fact");
            }
        }
    }

    let compacted = compact_due_dossiers_deterministic(&mut v2, 50).expect("compact dossiers");
    assert!(
        compacted >= 1,
        "after 50 turns of facts on Orrin Pike, at least one EntityDossier must compact"
    );

    // At Turn 50: measure retrieval & Pass-1 context assembly latency and verify ZERO AMNESIA!
    v2.runtime.current_place_id = "sunken_ribs_cistern".to_owned();
    v2.runtime.current_turn = 50;
    let present = vec!["npc:orrin_pike".to_owned(), "npc:vesper_kane".to_owned()];
    let focus = vec![
        "npc:orrin_pike".to_owned(),
        "npc:vesper_kane".to_owned(),
        "history:leviathan_fall".to_owned(),
    ];
    let query = RetrievalQuery {
        audience: MemoryAudience::Dm,
        current_place_id: Some("sunken_ribs_cistern".to_owned()),
        present_entity_ids: present.clone(),
        focus_entity_ids: focus.clone(),
        query_text:
            "Orrin Pike promise ferry 4 silver price Leviathan fall trapdoor Vesper Kane dead"
                .to_owned(),
        query_embedding: None,
        current_turn: 50,
        current_world_min: None,
    };

    let t0 = Instant::now();
    let pack = retrieve_context(v2.graph(), &query, &config.memory);
    let retrieve_elapsed = t0.elapsed();

    let t1 = Instant::now();
    let (pass1_facts, _pass1_pack) = build_pass1_v2_facts(
        &v2,
        &Pass1ContextInput {
            constraints: &constraints,
            atlas_context: "Marrowharbor: Sunken Ribs Cistern",
            current_room: json!({ "place_id": "sunken_ribs_cistern" }),
            heroes: &heroes,
            present_entity_ids: &present,
            focus_entity_ids: &focus,
            recent_rolls: &[],
            transcript: &[],
            actor_seat: 1,
            actor_name: "Kaelen",
            action_kind: "talk",
            action_text: "Remind Orrin of our oath, the 4 silver ferry price, the Leviathan fall, \
                          the cistern trapdoor, and Vesper Kane's death.",
            action_target: Some("Orrin Pike"),
            due_world_cues: &[],
        },
    );
    let pass1_elapsed = t1.elapsed();
    let pass1_str = serde_json::to_string(&pass1_facts).expect("serialize pass1");

    println!(
        "ENGINE_V2_50_TURN_BENCH retrieve_us={} pass1_us={} facts_recalled={} dossiers={}",
        retrieve_elapsed.as_micros(),
        pass1_elapsed.as_micros(),
        pack.recalled_facts.len(),
        pack.entity_dossiers.len()
    );

    assert!(
        retrieve_elapsed.as_micros() < 2_000,
        "50-turn retrieval must complete in < 2 ms, took {} us",
        retrieve_elapsed.as_micros()
    );
    assert!(
        pass1_str.contains("Factor debt ledger"),
        "Turn-2 promise must be recalled at Turn 50"
    );
    assert!(
        pass1_str.contains("Salt-Bone Leviathan"),
        "Turn-3 world history must be recalled at Turn 50"
    );
    assert!(
        pass1_str.contains("4 silver pieces"),
        "Turn-4 harvested ferry price must be recalled at Turn 50"
    );
    assert!(
        pass1_str.contains("Hidden iron trapdoor"),
        "Turn-5 discovered trapdoor must be recalled at Turn 50"
    );
    assert!(
        pass1_str.contains("Vesper Kane")
            && v2
                .graph()
                .entity("npc:vesper_kane")
                .is_some_and(|card| card.status == EntityStatus::Dead),
        "Turn-10 NPC death must remain canonical at Turn 50"
    );
}

#[test]
fn lossless_story_ingestion_and_atlas_preserve_true_scene_placement_and_history() {
    let story = sample_plotted_story();
    let atlas = atlas_from_story(&story);
    let heroes = sample_heroes();
    let config = NarrativeEngineConfig::default().sanitized();

    let region = atlas.active_region().expect("story region");
    assert!(
        region.look.contains("drowned lighthouse bell"),
        "RegionAtlas.look must preserve story setting/hook"
    );
    assert_eq!(region.nodes.len(), 3);
    let scene1_id = story_scene_atlas_id(&story, "fog_wharf");
    let scene2_id = story_scene_atlas_id(&story, "salt_countinghouse");
    let scene3_id = story_scene_atlas_id(&story, "reef_lantern_tower");
    assert_eq!(atlas.party_location, scene1_id);

    let scene1 = region.nodes.get(&scene1_id).expect("scene 1");
    let scene2 = region.nodes.get(&scene2_id).expect("scene 2");
    let scene3 = region.nodes.get(&scene3_id).expect("scene 3");
    assert!(
        scene1.npcs.iter().any(|n| n.name == "Dora Bell"),
        "Scene 1 must have Dora Bell"
    );
    assert!(
        !scene1.npcs.iter().any(|n| n.name == "Harbor Master Vane"),
        "Harbor Master Vane must NOT be crammed into Scene 1"
    );
    assert!(
        scene2.npcs.iter().any(|n| n.name == "Harbor Master Vane"),
        "Harbor Master Vane must live in Scene 2"
    );
    assert!(
        scene3.npcs.iter().any(|n| n.name == "Keeper Sol"),
        "Keeper Sol must live in Scene 3"
    );
    assert!(
        scene1
            .open_hooks
            .iter()
            .any(|hook| hook.contains("Kelp Arch") || hook.contains("Bell-Rope Bridge")),
        "Way stages must flow into source place open_hooks"
    );

    let (runtime, graph) = seed_v2_from_plotted_story(&story, &atlas, &heroes, &config);
    assert_eq!(runtime.charter.genre, StoryGenre::Mystery);
    assert_eq!(runtime.charter.active_tension, story.hook);
    assert_eq!(runtime.closing_questions, story.closing_questions);
    assert!(
        runtime.charter.history.len() >= 2,
        "Plotted story ingestion must seed at least 2 WorldHistoryEntry records"
    );
    assert_eq!(runtime.encounters.len(), 1);
    assert_eq!(runtime.surprises.len(), 1);

    // Every character placed at their TRUE scene place_id.
    assert_eq!(
        infer_character_scene_id(&story, "harbor_master_vane"),
        "salt_countinghouse"
    );
    let vane = graph.entity("harbor_master_vane").expect("Vane card");
    assert_eq!(vane.location_id.as_deref(), Some(scene2_id.as_str()));
    assert!(
        vane.backstory
            .as_deref()
            .is_some_and(|b| b.contains("Mortgaged the harbor treasury"))
    );
    let sol = graph.entity("keeper_sol").expect("Sol card");
    assert_eq!(sol.location_id.as_deref(), Some(scene3_id.as_str()));

    let active_facts: Vec<_> = graph.facts().filter(|f| f.is_active()).collect();
    assert!(
        active_facts
            .iter()
            .any(|f| f.visibility == FactVisibility::DmOnly && f.text.contains(&story.truth)),
        "Story truth must be preserved as DmOnly fact"
    );
    assert!(
        active_facts.iter().any(|f| {
            f.visibility == FactVisibility::DmOnly
                && f.text.contains(&story.culprit)
                && f.text.contains(&story.motive)
        }),
        "Culprit and motive must be preserved"
    );
    assert!(
        active_facts.iter().any(|f| {
            f.kind == FactKind::Secret
                && f.text.contains("reef lantern shuttered")
                && f.reveal_conditions
                    .as_deref()
                    .is_some_and(|rc| rc.contains("oil ledger"))
        }),
        "Character secrets + reveal_conditions must be preserved"
    );
    assert!(
        active_facts
            .iter()
            .any(|f| f.kind == FactKind::Relationship && f.text.contains("old_friends")),
        "Story bonds must be preserved"
    );
    assert!(
        active_facts
            .iter()
            .any(|f| f.text.contains("ev_oil_ledger") || f.text.contains("Altered oil ledger")),
        "Evidence DAG must be preserved in memory graph"
    );
    assert!(
        active_facts
            .iter()
            .any(|f| f.text.contains("Kelp Arch") || f.text.contains("Bell-Rope Bridge")),
        "Way stages must be preserved in memory graph"
    );
}

#[tokio::test]
async fn dynamic_world_forge_retries_once_on_validation_error_and_builds_custom_atlas() {
    let config = NarrativeEngineConfig::default().sanitized();
    let constraints = SessionZeroConstraints::default();
    let heroes = sample_heroes();
    let valid_world = deterministic_grounded_wonder_world(None, &heroes, &config, None);
    let mut invalid_world = valid_world.clone();
    invalid_world.blueprint.factions.truncate(1);
    invalid_world.blueprint.charter.history.clear();

    let runtime = scripted_runtime(vec![
        serde_json::to_value(&invalid_world).expect("serialize invalid"),
        serde_json::to_value(&valid_world).expect("serialize valid"),
    ]);
    let route = storyteller_route_with_override(&runtime, None).expect("route");

    let (forged, atlas) =
        forge_world_with_route(&route, None, &constraints, &heroes, &config, None)
            .await
            .expect("forge should recover on retry");
    assert_eq!(forged.blueprint.factions.len(), 3);
    assert_eq!(forged.blueprint.charter.history.len(), 3);
    assert_ne!(
        atlas.active_region().expect("region").title,
        "Lantern Crossroads",
        "forged atlas must replace hardcoded Lantern Crossroads"
    );
}

#[test]
fn history_affects_story_callbacks_surface_in_pass1_and_pass2() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = NarrativeEngineConfig::default().sanitized();
    let constraints = SessionZeroConstraints::default();
    let heroes = sample_heroes();
    let forged = deterministic_grounded_wonder_world(None, &heroes, &config, None);

    let mut v2 = NarrativeV2State::load_or_new_with_config(dir.path(), config).expect("v2");
    let mut graph = InMemoryFactGraph::default();
    let runtime = StoryRuntimeState::from_forged_world(
        forged.blueprint,
        "tide_bell_spire".to_owned(),
        &mut graph,
        0,
    );
    v2.replace_state(runtime, graph).expect("seed");
    v2.runtime.current_place_id = "tide_bell_spire".to_owned();
    v2.runtime.current_turn = 4;

    let present = vec!["npc:corvus_hale".to_owned()];
    let focus = vec!["faction:tide_bell_wardens".to_owned()];
    let (pass1, _p1_pack) = build_pass1_v2_facts(
        &v2,
        &Pass1ContextInput {
            constraints: &constraints,
            atlas_context: "Tide-Bell Spire",
            current_room: json!({ "place_id": "tide_bell_spire" }),
            heroes: &heroes,
            present_entity_ids: &present,
            focus_entity_ids: &focus,
            recent_rolls: &[],
            transcript: &[],
            actor_seat: 1,
            actor_name: "Kaelen",
            action_kind: "talk",
            action_text: "Ask Warden Corvus why the third bell rings flat at dusk.",
            action_target: Some("Warden Corvus Hale"),
            due_world_cues: &[],
        },
    );
    let pass1_str = serde_json::to_string(&pass1).expect("pass1 json");
    assert!(
        pass1_str.contains("The Night the Third Bell Cracked"),
        "Pass 1 must surface relevant world history for the active place/faction"
    );

    let (pass2, _p2_pack) = build_pass2_v2_npc_facts(
        &v2,
        &Pass2NpcContextInput {
            speaker_id_or_name: "npc:corvus_hale",
            place_id: "tide_bell_spire",
            place_name: "Tide-Bell Spire",
            pass1_narration: "Corvus looks out over the fogged breakwater.",
            beat_intent: None,
            room_blueprint: None,
            room_state: None,
            current_action_actor: "Kaelen",
            current_action_kind: "talk",
            current_action_text: "Tell us about the cracked bell and the Toll Mutiny.",
            extra_legitimate_knowledge: &[],
        },
    );
    let pass2_str = serde_json::to_string(&pass2).expect("pass2 json");
    assert!(
        pass2_str.contains("The Night the Third Bell Cracked"),
        "Pass 2 NPC prompt must include public world history callbacks relevant to their place/faction"
    );
}

#[test]
fn env_var_runtime_configurability_overrides_all_narrative_and_memory_knobs() {
    let mut env = BTreeMap::new();
    env.insert("DF_NARRATIVE_HARVESTER_ENABLED", "false");
    env.insert("DF_NARRATIVE_HARVESTER_MODEL", "gpt-5-nano");
    env.insert("DF_NARRATIVE_VERIFIER_ENABLED", "false");
    env.insert("DF_NARRATIVE_VERIFIER_MODEL", "gpt-5-mini");
    env.insert("DF_NARRATIVE_MAX_EXCHANGE_BEATS", "5");
    env.insert("DF_NARRATIVE_PASS2_TIMEOUT_MS", "4500");
    env.insert("DF_NARRATIVE_FORGE_PLACES_MIN", "6");
    env.insert("DF_NARRATIVE_FORGE_PLACES_MAX", "9");
    env.insert("DF_NARRATIVE_HISTORY_ERAS_COUNT", "4");
    env.insert("DF_NARRATIVE_FACTIONS_COUNT", "4");
    env.insert("DF_NARRATIVE_FRONTS_COUNT", "3");
    env.insert("DF_NARRATIVE_TRANSCRIPT_TAIL", "8");
    env.insert("DF_NARRATIVE_WORLD_CLOCK_BRIDGE", "false");
    env.insert("DF_MEMORY_MAX_CONTEXT_CHARS", "16000");
    env.insert("DF_MEMORY_MAX_PROMPT_FACTS", "42");
    env.insert("DF_MEMORY_DOSSIER_THRESHOLD", "9");

    let cfg = NarrativeEngineConfig::from_lookup(&|k| env.get(k).map(|v| (*v).to_owned()));
    assert!(!cfg.harvester_enabled);
    assert_eq!(cfg.harvester_model.as_deref(), Some("gpt-5-nano"));
    assert!(!cfg.verifier_enabled);
    assert_eq!(cfg.verifier_model.as_deref(), Some("gpt-5-mini"));
    assert_eq!(cfg.max_exchange_beats, 5);
    assert_eq!(cfg.pass2_timeout_ms, 4_500);
    assert_eq!(cfg.forge_places_min, 6);
    assert_eq!(cfg.forge_places_max, 9);
    assert_eq!(cfg.history_eras_count, 4);
    assert_eq!(cfg.factions_count, 4);
    assert_eq!(cfg.fronts_count, 3);
    assert_eq!(cfg.transcript_tail, 8);
    assert!(!cfg.world_clock_bridge);
    assert_eq!(cfg.memory.max_context_chars, 16_000);
    assert_eq!(cfg.memory.max_prompt_facts, 42);
    assert_eq!(cfg.memory.dossier_threshold, 9);

    let dir = tempfile::tempdir().expect("tempdir");
    let state = NarrativeV2State::load_or_new_with_config(dir.path(), cfg.clone()).expect("v2");
    assert_eq!(state.config, cfg);
}

#[tokio::test]
async fn pause_save_resume_and_rewind_roundtrip_for_free_roam_and_story_mode() {
    for mode in [AdventureMode::FreeRoam, AdventureMode::Story] {
        let (_dir, app, _log) = build_v2_test_app();
        if mode == AdventureMode::Story {
            let story_file = story_path(&app);
            write_story(&story_file, &sample_plotted_story()).expect("write story");
        }

        let config = NarrativeEngineConfig::default().sanitized();
        let heroes = sample_heroes();
        let forged = deterministic_grounded_wonder_world(None, &heroes, &config, None);
        let mut graph = InMemoryFactGraph::default();
        let runtime = StoryRuntimeState::from_forged_world(
            forged.blueprint,
            forged.opening_place_id.clone(),
            &mut graph,
            0,
        );

        app.narrative().with_v2_mut(&app, |v2| {
            v2.replace_state(runtime, graph).expect("seed");
            v2.memory
                .apply_delta(FactDelta::AssertFact(NewFact {
                    id: None,
                    kind: FactKind::Promise,
                    text: "Turn 2 canonical promise survives pause/resume and rewind.".to_owned(),
                    subject_id: "npc:orrin_pike".to_owned(),
                    related_ids: Vec::new(),
                    place_id: Some("salt_rib_pier".to_owned()),
                    witness_ids: Vec::new(),
                    visibility: FactVisibility::Party,
                    salience: 5,
                    valid_from_world_min: 540,
                    created_turn: 2,
                    source_turn_seq: 2,
                    reveal_conditions: None,
                    embedding: None,
                }))
                .expect("turn 2 fact");
            v2.memory
                .apply_delta(FactDelta::AssertFact(NewFact {
                    id: None,
                    kind: FactKind::Event,
                    text: "Turn 5 transient rumor that must vanish on rewind to turn 2.".to_owned(),
                    subject_id: "npc:orrin_pike".to_owned(),
                    related_ids: Vec::new(),
                    place_id: Some("salt_rib_pier".to_owned()),
                    witness_ids: Vec::new(),
                    visibility: FactVisibility::Public,
                    salience: 3,
                    valid_from_world_min: 600,
                    created_turn: 5,
                    source_turn_seq: 5,
                    reveal_conditions: None,
                    embedding: None,
                }))
                .expect("turn 5 fact");
            v2.save_all().expect("save v2 files");
        });

        let mut checkpoint = LiveSessionCheckpoint {
            adventure_title: "Marrowharbor".to_owned(),
            adventure_mode: mode.key().to_owned(),
            current_location: "Salt-Rib Pier".to_owned(),
            turn_number: 5,
            hero_visual_conditions: BTreeMap::from([(1, "soaked in cold brine".to_owned())]),
            npc_voice_aliases: BTreeMap::from([(
                "Orrin Pike".to_owned(),
                "voice_orrin".to_owned(),
            )]),
            ..LiveSessionCheckpoint::default()
        };
        save_checkpoint(&app, &checkpoint);

        let saved = capture_live(
            &app,
            format!("save_{:?}", mode).to_lowercase(),
            Vec::new(),
            RunnerResumeState::default(),
            true,
        )
        .await
        .expect("capture_live");
        assert!(
            saved.story_memory.is_some(),
            "save must capture story-memory.json"
        );
        assert!(
            saved.story_runtime_v2.is_some(),
            "save must capture story-runtime-v2.json"
        );
        let saved_cp: LiveSessionCheckpoint = serde_json::from_value(
            saved
                .live_checkpoint
                .clone()
                .expect("live_checkpoint captured"),
        )
        .expect("decode captured checkpoint");
        assert_eq!(
            saved_cp.hero_visual_conditions.get(&1).map(String::as_str),
            Some("soaked in cold brine")
        );
        assert_eq!(
            saved_cp
                .npc_voice_aliases
                .get("Orrin Pike")
                .map(String::as_str),
            Some("voice_orrin")
        );

        app.narrative().reset_v2(&app);
        checkpoint.hero_visual_conditions.clear();
        checkpoint.npc_voice_aliases.clear();
        save_checkpoint(&app, &checkpoint);

        restore_live(&app, &saved, &[1])
            .await
            .expect("restore_live");
        app.narrative().reload_v2(&app);

        let restored_checkpoint = load_checkpoint(&app).expect("restored checkpoint");
        assert_eq!(
            restored_checkpoint
                .hero_visual_conditions
                .get(&1)
                .map(String::as_str),
            Some("soaked in cold brine")
        );
        assert_eq!(
            restored_checkpoint
                .npc_voice_aliases
                .get("Orrin Pike")
                .map(String::as_str),
            Some("voice_orrin")
        );

        app.narrative().with_v2_mut(&app, |v2| {
            assert!(
                v2.graph()
                    .facts()
                    .any(|f| f.is_active() && f.text.contains("Turn 5 transient rumor"))
            );
            v2.rewind_to_turn_seq(2).expect("rewind to turn 2");
            assert!(
                v2.graph()
                    .facts()
                    .any(|f| f.is_active() && f.text.contains("Turn 2 canonical promise")),
                "Turn-2 fact must survive rewind"
            );
            assert!(
                !v2.graph()
                    .facts()
                    .any(|f| f.is_active() && f.text.contains("Turn 5 transient rumor")),
                "Turn-5 fact must be purged by rewind"
            );
        });
    }
}

#[tokio::test]
async fn battle_aftermath_writeback_records_fates_wounds_room_damage_and_loot() {
    let (_dir, app, _log) = build_v2_test_app();
    let config = NarrativeEngineConfig::default().sanitized();
    let heroes = sample_heroes();
    let forged = deterministic_grounded_wonder_world(None, &heroes, &config, None);
    let mut atlas = build_atlas_from_forged_world(&forged);
    atlas.party_location = "salt_rib_pier".to_owned();

    let mut graph = InMemoryFactGraph::default();
    let runtime = StoryRuntimeState::from_forged_world(
        forged.blueprint,
        forged.opening_place_id.clone(),
        &mut graph,
        0,
    );
    let mut v2 =
        NarrativeV2State::load_or_new_with_config(app.seats().directory(), config).expect("v2");
    v2.replace_state(runtime, graph).expect("seed");

    let aftermath = BattleAftermathInput {
        encounter_id: "enc_pier_ambush".to_owned(),
        place_id: "salt_rib_pier".to_owned(),
        outcome_summary: "Party repelled the bailiff ambush on Salt-Rib Pier.".to_owned(),
        victory: true,
        npc_fates: vec![
            BattleNpcFate {
                entity_id: "npc:vesper_kane".to_owned(),
                status: EntityStatus::Dead,
                reason: "Fell off the pier during round 3".to_owned(),
            },
            BattleNpcFate {
                entity_id: "npc:bren_salt".to_owned(),
                status: EntityStatus::Fled,
                reason: "Swam toward the outer breakwater".to_owned(),
            },
        ],
        hero_wounds: vec![BattleHeroWound {
            seat: 1,
            hero_id: Some("hero:1".to_owned()),
            hero_name: "Kaelen".to_owned(),
            condition: Some("limping with a salt-stung shoulder gash".to_owned()),
            hp_summary: Some("7/24 HP".to_owned()),
        }],
        room_state_changes: vec![
            "Shattered oil cask leaking blue fire along the planks".to_owned(),
        ],
        loot_gained: vec!["Vesper's silver tally key".to_owned()],
        turn: 12,
        turn_seq: 12,
    };

    let created = apply_battle_aftermath(&mut v2, &mut atlas, &aftermath).expect("apply aftermath");
    assert!(created.len() >= 5);
    assert_eq!(
        v2.graph().entity("npc:vesper_kane").map(|c| c.status),
        Some(EntityStatus::Dead)
    );
    assert_eq!(
        v2.graph().entity("npc:bren_salt").map(|c| c.status),
        Some(EntityStatus::Fled)
    );
    assert!(v2.graph().facts().any(|f| {
        f.is_active()
            && f.kind == FactKind::Condition
            && f.text.contains("salt-stung shoulder gash")
    }));
    assert!(
        v2.graph()
            .facts()
            .any(|f| f.is_active() && f.text.contains("Vesper's silver tally key"))
    );
    let pier_node = atlas
        .active_region()
        .expect("region")
        .nodes
        .get("salt_rib_pier")
        .expect("pier node");
    assert!(
        pier_node.room_blueprint.as_ref().is_some_and(|bp| bp
            .discovered_features
            .iter()
            .any(|f| f.contains("Shattered oil cask")))
            || pier_node
                .open_hooks
                .iter()
                .any(|f| f.contains("Shattered oil cask")),
        "room damage must persist into WorldAtlas"
    );

    app.narrative().set_atlas(atlas);
    let summary = BattleSummary {
        level: "34eb266d".to_owned(),
        encounter_id: Some("enc_belfry_clash".to_owned()),
        outcome: "victory".to_owned(),
        winner: Some("heroes".to_owned()),
        rounds: 4,
        hero_hp: vec![HeroBattleHp {
            id: "kaelen".to_owned(),
            name: "Kaelen".to_owned(),
            hit_points: 5,
            maximum: 24,
        }],
        finished_at_ms: 1_700_000_000_000,
    };
    let _ = finish_battle(&app, Some(summary)).await;
    app.narrative().with_v2_ref(&app, |live_v2| {
        assert!(
            live_v2.graph().facts().any(|f| f.is_active()
                && f.kind == FactKind::Ruling
                && f.text.contains("enc_belfry_clash")),
            "finish_battle must automatically commit BattleSummary into NarrativeV2State"
        );
    });
}

#[test]
fn arc_1_to_arc_2_sequel_continuity_preserves_deaths_allies_factions_and_promises() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = NarrativeEngineConfig::default().sanitized();
    let constraints = SessionZeroConstraints::default();
    let heroes = sample_heroes();
    let forged = deterministic_grounded_wonder_world(None, &heroes, &config, None);
    let mut graph = InMemoryFactGraph::default();
    let runtime = StoryRuntimeState::from_forged_world(
        forged.blueprint,
        forged.opening_place_id.clone(),
        &mut graph,
        0,
    );
    let mut v2 = NarrativeV2State::load_or_new_with_config(dir.path(), config.clone()).expect("v2");
    v2.replace_state(runtime, graph).expect("seed");

    let handoff = v2
        .with_graph_and_runtime_mut(|rt, g| {
            g.apply_delta(FactDelta::SetEntityStatus {
                entity_id: "npc:vesper_kane".to_owned(),
                status: EntityStatus::Dead,
                reason: "Defeated in the Arc 1 climax".to_owned(),
                turn: 18,
                world_min: 1_200,
            })
            .expect("kill Vesper");
            g.apply_delta(FactDelta::AssertFact(NewFact {
                id: None,
                kind: FactKind::Promise,
                text: "Sera promised to deliver the salvaged Tide-Bell charter to the capital."
                    .to_owned(),
                subject_id: "npc:orrin_pike".to_owned(),
                related_ids: Vec::new(),
                place_id: Some("salt_rib_pier".to_owned()),
                witness_ids: Vec::new(),
                visibility: FactVisibility::Party,
                salience: 5,
                valid_from_world_min: 1_200,
                created_turn: 18,
                source_turn_seq: 18,
                reveal_conditions: None,
                embedding: None,
            }))
            .expect("assert unresolved promise");
            rt.archive_arc_for_sequel(
                "The Black Brine of Marrowharbor",
                "Arc 1 closed with the black-brine cistern sealed and Vesper Kane fallen.",
                g,
                18,
            )
        })
        .expect("archive arc 1");

    assert_eq!(handoff.latest_arc.arc_number, 1);
    assert_eq!(handoff.next_arc_number, 2);
    assert!(
        handoff
            .fallen_npc_notes
            .iter()
            .any(|note| note.contains("Vesper Kane"))
    );
    assert!(
        handoff
            .unresolved_promises
            .iter()
            .any(|p| p.contains("Tide-Bell charter"))
    );
    assert!(!handoff.surviving_npc_notes.is_empty());

    let (_inst, prompt_facts, _schema) =
        build_dynamic_world_forge_prompt(None, &constraints, &heroes, &config, Some(&handoff));
    let prompt_str = serde_json::to_string(&prompt_facts).expect("prompt json");
    assert!(prompt_str.contains("Vesper Kane"));
    assert!(prompt_str.contains("Tide-Bell charter"));
    assert!(prompt_str.contains("Orrin Pike"));
}

#[test]
fn resilient_spatial_update_commits_valid_discoveries_when_one_secondary_item_fails() {
    let mut atlas = WorldAtlas::seed_free_roam();
    let initial_node_count = atlas.active_region().expect("region").nodes.len();

    let discoveries = vec![
        PlaceDiscovery {
            id: "smugglers_cellar".to_owned(),
            name: "Smugglers' Cellar".to_owned(),
            kind: PlaceKind::Dungeon,
            scale: PlaceScale::Room,
            parent_id: None,
            from_place_id: atlas.party_location.clone(),
            edge_label: "Trapdoor stairs down".to_owned(),
            edge_kind: EdgeKind::Door,
            compass: Some(CompassDir::Down),
            visibility: DiscoveryState::Seen,
            rumor_note: Some("Low stone cellar beneath the hearth.".to_owned()),
        },
        PlaceDiscovery {
            id: "broken_link".to_owned(),
            name: "Phantom Room".to_owned(),
            kind: PlaceKind::Room,
            scale: PlaceScale::Room,
            parent_id: None,
            from_place_id: "nonexistent_place_id".to_owned(),
            edge_label: "Nowhere".to_owned(),
            edge_kind: EdgeKind::Road,
            compass: None,
            visibility: DiscoveryState::Seen,
            rumor_note: None,
        },
    ];
    let mutations = vec![PlaceMutation {
        place_id: "nonexistent_place_id".to_owned(),
        mark_cleared: true,
        ..PlaceMutation::default()
    }];

    let (outcome, rejected) =
        apply_spatial_update_resilient(&mut atlas, SpatialUpdate::Stay, &discoveries, &mutations);
    assert!(outcome.is_ok(), "primary spatial update must succeed");
    assert!(
        !rejected.is_empty(),
        "invalid secondary items must be reported in rejected"
    );

    let region = atlas.active_region().expect("region");
    assert_eq!(
        region.nodes.len(),
        initial_node_count + 1,
        "valid discovery must commit even when a secondary discovery & mutation fail"
    );
    assert!(
        region.nodes.contains_key("smugglers_cellar"),
        "Smugglers' Cellar must exist in WorldAtlas"
    );
    assert!(
        region
            .edges
            .iter()
            .any(|e| e.to == "smugglers_cellar" && e.state == EdgeState::Open)
    );
}

#[tokio::test]
async fn targeted_semantic_verifier_is_zero_cost_when_not_needed_and_flags_spoiler_leak() {
    let config = NarrativeEngineConfig::default().sanitized();
    let heroes = sample_heroes();
    let forged = deterministic_grounded_wonder_world(None, &heroes, &config, None);
    let mut graph = InMemoryFactGraph::default();
    let runtime = StoryRuntimeState::from_forged_world(
        forged.blueprint,
        forged.opening_place_id.clone(),
        &mut graph,
        0,
    );

    let clean_proposal = DirectorProposal {
        narration: "Rain patters against the lantern glass.".to_owned(),
        scene_npc_ids: vec!["npc:orrin_pike".to_owned()],
        occupant_npc_ids: Vec::new(),
        npc_beat_intent: None,
        target_place_id: None,
        allowed_exit_ids: Vec::new(),
        fact_deltas: Vec::new(),
        clock_deltas: Vec::new(),
        transition_reasons: Vec::new(),
        failed_roll_occurred: false,
        claimed_mechanical_outcomes: Vec::new(),
        resolved_mechanical_outcomes: Vec::new(),
    };
    let clean_verdict = CanonGate::validate(&graph, &runtime, &clean_proposal);
    assert!(!clean_verdict.needs_semantic_verifier);

    // Zero LLM calls when `verify_turn_semantics` short-circuits on clean verdict!
    let (_dir, app, _log) = build_v2_test_app();
    let empty_runtime = scripted_runtime(Vec::new());
    app.set_text(empty_runtime);
    let skipped = super::engine_v2::verify_turn_semantics(
        &app,
        &config,
        &VerifyTurnInput {
            gate_verdict: &clean_verdict,
            graph: &graph,
            narration: &clean_proposal.narration,
            npc_line: None,
            resolved_mechanics: &[],
            failed_roll: false,
        },
    )
    .await;
    assert!(skipped.passed, "clean turn must short-circuit with 0 calls");

    // When verifier IS invoked, it catches spoiler leaks cleanly!
    let verifier_runtime = scripted_runtime(vec![json!({
        "passed": false,
        "spoiler_leak": true,
        "authority_violation": false,
        "reason": "Narration revealed Tamsin's unrevealed Cistern Valve Four secret."
    })]);
    let verifier_route = storyteller_route_with_override(&verifier_runtime, None).expect("route");
    let caught = verify_turn_semantics_with_route(
        &verifier_route,
        "Tamsin immediately confesses she broke Cistern Valve Four.",
        None,
        &["Tamsin drilled Cistern Valve Four too deep.".to_owned()],
        &[],
        false,
    )
    .await
    .expect("verifier result");
    assert!(!caught.passed);
    assert!(caught.spoiler_leak);
    assert!(caught.reason.contains("Cistern Valve Four"));
}

#[test]
fn backstory_profiles_and_baseline_moods_seed_for_world_forge_plotted_story_and_heroes() {
    let config = NarrativeEngineConfig::default().sanitized();
    let heroes = sample_heroes();

    // 1. Marrowharbor fallback cast has vivid distinct backstory_profile & baseline_mood.
    let forged = deterministic_grounded_wonder_world(None, &heroes, &config, None);
    let npcs: Vec<_> = forged
        .blueprint
        .cast
        .iter()
        .filter(|card| card.kind == EntityKind::Npc)
        .collect();
    assert!(npcs.len() >= 6);
    let mut distinct_moods = std::collections::BTreeSet::new();
    for npc in &npcs {
        let profile = npc
            .backstory_profile
            .as_ref()
            .expect("every fallback NPC must carry a backstory_profile");
        assert!(!profile.formative_wound_or_loss.trim().is_empty());
        assert!(!profile.core_drive_or_pride.trim().is_empty());
        assert!(!profile.emotional_triggers.is_empty());
        assert!(!profile.coping_style.trim().is_empty());
        assert!(!profile.speech_cadence.trim().is_empty());
        assert_eq!(npc.emotional_state.primary_emotion, profile.baseline_mood);
        distinct_moods.insert(profile.baseline_mood);
    }
    assert!(
        distinct_moods.len() >= 5,
        "expected distinct baseline moods across fallback cast, got {distinct_moods:?}"
    );

    // 2. Hero snapshots with non-empty backstory populate backstory_profile & emotional_state.
    let hero_card = entity_card_from_hero_snapshot(&heroes[0], "salt_rib_pier");
    assert!(hero_card.backstory_profile.is_some());
    assert_eq!(
        hero_card.emotional_state.primary_emotion,
        EmotionalTone::Hopeful
    );

    // 3. World Forge schema requires backstory_profile and parser handles both present & omitted.
    let (_instr, _facts, schema) = build_dynamic_world_forge_prompt(
        None,
        &SessionZeroConstraints::default(),
        &heroes,
        &config,
        None,
    );
    let cast_req = schema["properties"]["blueprint"]["properties"]["cast"]["items"]["required"]
        .as_array()
        .expect("cast required array");
    assert!(
        cast_req.iter().any(|field| field == "backstory_profile"),
        "World Forge schema must require backstory_profile on cast items"
    );

    let mut raw_forged = serde_json::to_value(&forged).expect("serialize forged");
    raw_forged["blueprint"]["cast"][0]
        .as_object_mut()
        .unwrap()
        .remove("emotional_state");
    raw_forged["blueprint"]["cast"][1]
        .as_object_mut()
        .unwrap()
        .remove("backstory_profile");
    raw_forged["blueprint"]["cast"][1]
        .as_object_mut()
        .unwrap()
        .remove("emotional_state");
    let parsed = parse_forged_world_output(&raw_forged).expect("parse forged output");
    assert_eq!(
        parsed.blueprint.cast[0].emotional_state.primary_emotion,
        EmotionalTone::Weary,
        "parser must seed emotional_state from backstory_profile.baseline_mood"
    );
    assert!(parsed.blueprint.cast[1].backstory_profile.is_none());
    assert_eq!(
        parsed.blueprint.cast[1].emotional_state.primary_emotion,
        EmotionalTone::Calm
    );

    // 4. Plotted Story ingestion synthesizes backstory_profile & baseline_mood for NPCs and heroes.
    let story = sample_plotted_story();
    let atlas = atlas_from_story(&story);
    let (runtime, graph) = seed_v2_from_plotted_story(&story, &atlas, &heroes, &config);
    let dir = tempfile::tempdir().expect("tempdir");
    let mut v2 = NarrativeV2State::empty_in_dir(dir.path());
    v2.replace_state(runtime, graph).expect("seed state");

    let dora = v2.graph().entity("dora_bell").expect("dora_bell card");
    let dora_profile = dora
        .backstory_profile
        .as_ref()
        .expect("plotted NPC must synthesize backstory_profile");
    assert!(
        dora_profile
            .formative_wound_or_loss
            .contains("fishing smack")
    );
    assert_eq!(dora.emotional_state.primary_emotion, EmotionalTone::Anxious);

    let vane = v2
        .graph()
        .entity("harbor_master_vane")
        .expect("harbor_master_vane card");
    assert_eq!(vane.emotional_state.primary_emotion, EmotionalTone::Bitter);

    // 5. Pass-1 and Pass-2 facts surface backstory_profile, emotional_state, & public acting_hero.
    let (pass1, _) = build_pass1_v2_facts(
        &v2,
        &Pass1ContextInput {
            constraints: &SessionZeroConstraints::default(),
            atlas_context: "",
            current_room: json!({}),
            heroes: &heroes,
            present_entity_ids: &["dora_bell".to_owned(), "hero:1".to_owned()],
            focus_entity_ids: &["dora_bell".to_owned()],
            recent_rolls: &[],
            transcript: &[],
            actor_seat: 1,
            actor_name: "Kaelen",
            action_kind: "talk",
            action_text: "Dora, tell us what you saw at Fog Wharf.",
            action_target: Some("Dora Bell"),
            due_world_cues: &[],
        },
    );
    let present = pass1["recalled_memory"]["present_entities"]
        .as_array()
        .expect("present_entities");
    let dora_p1 = present
        .iter()
        .find(|e| e["id"] == "dora_bell")
        .expect("dora in Pass-1 present_entities");
    assert!(dora_p1["backstory_profile"].is_object());
    assert_eq!(dora_p1["emotional_state"]["primary_emotion"], "anxious");

    v2.memory
        .apply_delta(FactDelta::UpdateEntityEmotion {
            entity_id: "dora_bell".to_owned(),
            emotion: EmotionalTone::Hopeful,
            intensity: 62,
            underlying_feeling: Some("relieved to have an honest listener".to_owned()),
            triggered_by: Some("Kaelen promised to protect her grandson".to_owned()),
            rapport_delta: 10,
            target_hero_id: Some("hero:1".to_owned()),
            hero_feeling: Some("cautiously trusting".to_owned()),
            turn: 1,
        })
        .expect("apply emotion shift");

    let (pass2, _) = build_pass2_v2_npc_facts(
        &v2,
        &Pass2NpcContextInput {
            speaker_id_or_name: "dora_bell",
            place_id: "fog_wharf",
            place_name: "Fog Wharf",
            pass1_narration: "Kaelen steps closer.",
            beat_intent: None,
            room_blueprint: None,
            room_state: None,
            current_action_actor: "Kaelen",
            current_action_kind: "talk",
            current_action_text: "We will keep your grandson safe.",
            extra_legitimate_knowledge: &[],
        },
    );
    assert!(pass2["npc"]["backstory_profile"].is_object());
    assert_eq!(
        pass2["npc"]["emotional_state"]["primary_emotion"],
        "hopeful"
    );
    assert_eq!(pass2["npc"]["emotional_state"]["intensity"], 62);
    assert_eq!(pass2["acting_hero"]["name"], "Kaelen");
    assert_eq!(
        pass2["acting_hero"]["npc_feeling_toward_hero"],
        "cautiously trusting"
    );
    let p2_text = serde_json::to_string(&pass2).expect("serialize pass2");
    assert!(
        !p2_text.contains("royal courier chest"),
        "Pass-2 must never leak DmOnly secrets inside acting_hero or npc facts"
    );
}

#[test]
fn emotional_shift_persists_updates_rapport_rewinds_and_decays_toward_baseline() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut config = NarrativeEngineConfig::default().sanitized();
    config.emotion_decay_turns = 2;
    let heroes = sample_heroes();
    let forged = deterministic_grounded_wonder_world(None, &heroes, &config, None);
    let mut graph = InMemoryFactGraph::new();
    let runtime = StoryRuntimeState::from_forged_world(
        forged.blueprint,
        forged.opening_place_id.clone(),
        &mut graph,
        0,
    );

    let mut v2 = NarrativeV2State::load_or_new_with_config(dir.path(), config.clone())
        .expect("init v2 state");
    v2.replace_state(runtime, graph).expect("seed state");

    let initial = v2.graph().entity("npc:orrin_pike").expect("orrin").clone();
    assert_eq!(
        initial.emotional_state.primary_emotion,
        EmotionalTone::Weary
    );
    let initial_rapport = initial.rapport;

    // Turn 2: shift Orrin to Furious (intensity 85, rapport -40 -> Guarded).
    v2.memory
        .apply_delta(FactDelta::UpdateEntityEmotion {
            entity_id: "npc:orrin_pike".to_owned(),
            emotion: EmotionalTone::Furious,
            intensity: 85,
            underlying_feeling: Some("afraid of losing his skiff".to_owned()),
            triggered_by: Some("Kaelen sided with the Salt-Debt Factors".to_owned()),
            rapport_delta: -40,
            target_hero_id: Some("hero:1".to_owned()),
            hero_feeling: Some("deeply resentful".to_owned()),
            turn: 2,
        })
        .expect("apply emotion shift");
    v2.runtime.current_turn = 2;
    v2.save_all().expect("save after shift");

    let mut reloaded =
        NarrativeV2State::load_or_new_with_config(dir.path(), config.clone()).expect("reload v2");
    let shifted = reloaded.graph().entity("npc:orrin_pike").expect("orrin");
    assert_eq!(
        shifted.emotional_state.primary_emotion,
        EmotionalTone::Furious
    );
    assert_eq!(shifted.emotional_state.intensity, 85);
    assert_eq!(shifted.rapport, initial_rapport - 40);
    assert_eq!(shifted.attitude, Attitude::Guarded);
    assert_eq!(
        shifted
            .emotional_state
            .toward_heroes
            .get("hero:1")
            .map(String::as_str),
        Some("deeply resentful")
    );

    // Calm ticks past emotion_decay_turns gradually settle intensity back to baseline Weary.
    for turn in 4..=8 {
        reloaded
            .with_graph_and_runtime_mut(|rt, g| {
                rt.current_turn = turn;
                rt.tick_world_time(5, None, g, &config, u64::from(turn))
            })
            .expect("calm tick");
    }
    let settled = reloaded.graph().entity("npc:orrin_pike").expect("orrin");
    assert_eq!(
        settled.emotional_state.primary_emotion,
        EmotionalTone::Weary,
        "after enough calm turns, NPC emotion must settle back to baseline_mood"
    );
    assert!(settled.emotional_state.intensity <= 35);

    // Rewinding back to turn 1 restores pre-shift state cleanly.
    reloaded.rewind_to_turn_seq(1).expect("rewind to turn 1");
    let rewound = reloaded.graph().entity("npc:orrin_pike").expect("orrin");
    assert_eq!(
        rewound.emotional_state.primary_emotion,
        EmotionalTone::Weary
    );
    assert_eq!(rewound.rapport, initial_rapport);
    assert!(!rewound.emotional_state.toward_heroes.contains_key("hero:1"));
}

#[test]
fn resolve_npc_and_narration_tts_expression_handles_expressive_flag_emotions_and_clean_display() {
    let grieving_state = EmotionalState {
        primary_emotion: EmotionalTone::Grieving,
        intensity: 80,
        underlying_feeling: Some("guilt over the lost cutter".to_owned()),
        triggered_by: Some("mention of the Third Bell".to_owned()),
        toward_heroes: BTreeMap::new(),
        last_shift_turn: 3,
    };

    // 1. expressive_tts = false forces clean text and Neutral delivery.
    let (disp_off, tts_off, expr_off) = resolve_npc_tts_expression(
        "[sighs] The bell still rings flat.",
        Some("[voice trembling] The bell... still rings flat."),
        VoiceDelivery::Solemn,
        Some(&grieving_state),
        false,
    );
    assert_eq!(disp_off, "The bell still rings flat.");
    assert_eq!(tts_off, "The bell still rings flat.");
    assert_eq!(
        expr_off,
        VoiceExpression::from_delivery(VoiceDelivery::Neutral)
    );

    // 2. expressive_tts = true lifts flat Neutral via EmotionalState and prepends suggested cue.
    let (disp_lifted, tts_lifted, expr_lifted) = resolve_npc_tts_expression(
        "He never made it back from the shoals.",
        None,
        VoiceDelivery::Neutral,
        Some(&grieving_state),
        true,
    );
    assert_eq!(disp_lifted, "He never made it back from the shoals.");
    assert!(!has_v3_audio_tags(&disp_lifted));
    assert!(tts_lifted.starts_with("[voice trembling] "));
    assert_eq!(expr_lifted.delivery, VoiceDelivery::Solemn);
    assert_eq!(expr_lifted.intensity, Some(80));
    assert_eq!(expr_lifted.eleven_v3_stability(), 0.0);

    // 3. Explicit spoken_performance preserved for TTS while display strips stray tags.
    let (disp_perf, tts_perf, expr_perf) = resolve_npc_tts_expression(
        "[whispers] Keep your lantern hooded.",
        Some("[whispers] Keep your lantern hooded... the bailiffs are watching."),
        VoiceDelivery::Whisper,
        None,
        true,
    );
    assert_eq!(disp_perf, "Keep your lantern hooded.");
    assert_eq!(
        tts_perf,
        "[whispers] Keep your lantern hooded... the bailiffs are watching."
    );
    assert_eq!(expr_perf.delivery, VoiceDelivery::Whisper);
    assert!(
        expr_perf.intensity.unwrap_or(0) >= 65,
        "high-drama delivery must enforce intensity floor >= 65"
    );

    // 4. Storyteller narration resolution: expressive vs disabled.
    let (narr_disp, narr_tts, narr_expr) = resolve_narration_tts_expression(
        "[lowers voice] Salt mist curls around the pier pilings.",
        Some("[lowers voice] Salt mist curls... around the pier pilings."),
        None,
        MusicMood::Mystery,
        true,
    );
    assert_eq!(narr_disp, "Salt mist curls around the pier pilings.");
    assert!(!has_v3_audio_tags(&narr_disp));
    assert_eq!(
        narr_tts,
        "[lowers voice] Salt mist curls... around the pier pilings."
    );
    assert_eq!(narr_expr.delivery, VoiceDelivery::Hushed);

    let (_, _, combat_expr) = resolve_narration_tts_expression(
        "Steel rings across the cobblestones!",
        None,
        Some(VoiceDelivery::Neutral),
        MusicMood::CombatStart,
        true,
    );
    assert_eq!(combat_expr.delivery, VoiceDelivery::Urgent);
    assert_eq!(combat_expr.intensity, Some(70));

    let (narr_disp_off, narr_tts_off, narr_expr_off) = resolve_narration_tts_expression(
        "[softly] Dawn breaks over the harbor.",
        Some("[softly] Dawn breaks over the harbor."),
        Some(VoiceDelivery::Warm),
        MusicMood::Victory,
        false,
    );
    assert_eq!(narr_disp_off, "Dawn breaks over the harbor.");
    assert_eq!(narr_tts_off, "Dawn breaks over the harbor.");
    assert_eq!(
        narr_expr_off,
        VoiceExpression::from_delivery(VoiceDelivery::Neutral)
    );
}
