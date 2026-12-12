use std::collections::HashMap;

use df_knowledge::memory::{
    Attitude, CharacterBackstoryProfile, EmotionalState, EmotionalTone, EntityCard, EntityKind,
    EntityStatus, FactDelta, FactKind, FactVisibility, InMemoryFactGraph, MemoryAudience,
    MemoryEngineConfig, NewFact, RetrievalQuery, WorldHistoryEntry, retrieve_context,
};

use crate::story_blueprint::{
    CharacterBond, CoherenceIssue, EncounterKind, StoryEncounter, StoryGenre, StorySurprise,
    SurpriseKind,
};

use super::clock::{DayPeriod, NpcScheduleSlot, WorldClock};
use super::config::{
    EMOTION_DECAY_TURNS_VARIABLE, EXPRESSIVE_TTS_VARIABLE, FACTIONS_COUNT_VARIABLE,
    FORGE_PLACES_MAX_VARIABLE, FORGE_PLACES_MIN_VARIABLE, FRONTS_COUNT_VARIABLE,
    HARVESTER_ENABLED_VARIABLE, HARVESTER_MODEL_VARIABLE, HISTORY_ERAS_COUNT_VARIABLE,
    LONG_REST_FRONT_TICKS_VARIABLE, MAX_EXCHANGE_BEATS_VARIABLE, NarrativeEngineConfig,
    PASS2_TIMEOUT_MS_VARIABLE, STALL_TURNS_WORLD_MOVE_VARIABLE, TENSION_DECAY_CALM_TURN_VARIABLE,
    TRANSCRIPT_TAIL_VARIABLE, TRAVEL_FRONT_THRESHOLD_MIN_VARIABLE, VERIFIER_ENABLED_VARIABLE,
    VERIFIER_MODEL_VARIABLE, WORLD_CLOCK_BRIDGE_VARIABLE,
};
use super::gate::{
    CanonGate, DirectorProposal, GateViolationKind, NpcBeatIntent, build_safe_npc_fallback,
};
use super::runtime::StoryRuntimeState;
use super::world_charter::{
    CONTENT_SAFETY_DIRECTIVE, ClockKind, Faction, FactionRelation, FactionRelationKind,
    ForgedSecret, ForgedWorldBlueprint, Front, GrimPortent, NarrativeClock, WorldCharter,
    validate_forged_world,
};

fn sample_npc(id: &str, name: &str, location: &str, faction: Option<&str>) -> EntityCard {
    EntityCard {
        id: id.to_owned(),
        kind: EntityKind::Npc,
        display_name: name.to_owned(),
        aliases: vec![name.to_owned()],
        status: EntityStatus::Alive,
        location_id: Some(location.to_owned()),
        faction_id: faction.map(str::to_owned),
        summary: format!("{name}, marrow-lantern factor of Boneharbor"),
        look: Some("blue-stained knuckles and oiled stormcoat".to_owned()),
        visual_condition: None,
        voice: None,
        motivations: vec!["protect the lantern monopoly".to_owned()],
        flaws_or_sore_spots: vec!["secretly indebted to the dockside smugglers".to_owned()],
        backstory: Some("Stole the Harbor Ledger before the flood.".to_owned()),
        backstory_profile: None,
        emotional_state: EmotionalState::default(),
        attitude: Attitude::Guarded,
        rapport: 0,
        created_turn: 0,
        updated_turn: 0,
    }
}

fn sample_forged_world() -> ForgedWorldBlueprint {
    let charter = WorldCharter {
        region_name: "Ribcage Harbor".to_owned(),
        genre: StoryGenre::Intrigue,
        tone: "salt-worn maritime fantasy with quiet dread".to_owned(),
        unmistakable_wonder: concat!(
            "A harbor built inside the petrified ribcage of a leviathan ",
            "whose marrow weeps blue lantern-oil."
        )
        .to_owned(),
        mundane_consequences: vec![
            "Marrow-tappers stain their knuckles pale blue and enforce a strict guild monopoly."
                .to_owned(),
        ],
        active_tension:
            "The Marrow Guild and Tideward Watch are racing to claim a newly cracked rib-vault."
                .to_owned(),
        cultural_norms: vec![
            "Never extinguish a stranger's blue salt-lantern without offering two copper."
                .to_owned(),
        ],
        world_rules: vec![
            "Blue marrow-oil flames gutter violet whenever drowned spirits draw near.".to_owned(),
        ],
        history: vec![
            WorldHistoryEntry {
                id: "era:great_stranding".to_owned(),
                era: "First Tide".to_owned(),
                title: "The Great Stranding".to_owned(),
                summary: "The sky-whale settled along the reef and became the harbor walls."
                    .to_owned(),
                years_ago: Some(240),
                affected_place_ids: vec!["place:salt_pier".to_owned()],
                affected_faction_ids: vec!["faction:marrow_guild".to_owned()],
                lingering_effects: vec![
                    "Marrow seepage rises highest during spring neap tides.".to_owned(),
                ],
                hooks_into_present: vec![
                    "An untouched rib-vault cracked open after last week's storm.".to_owned(),
                ],
                visibility: FactVisibility::Public,
                salience: 5,
            },
            WorldHistoryEntry {
                id: "era:salt_compact".to_owned(),
                era: "Second Charter".to_owned(),
                title: "The Salt Compact".to_owned(),
                summary: "Guildmasters and Watch captains split harbor tolls in blood-wax."
                    .to_owned(),
                years_ago: Some(60),
                affected_place_ids: vec!["place:rib_vault".to_owned()],
                affected_faction_ids: vec![
                    "faction:marrow_guild".to_owned(),
                    "faction:tideward_watch".to_owned(),
                ],
                lingering_effects: vec![
                    "Each side holds half of the brass seal needed to close the sea-gate."
                        .to_owned(),
                ],
                hooks_into_present: vec!["One half of the brass seal vanished at dusk.".to_owned()],
                visibility: FactVisibility::Public,
                salience: 4,
            },
        ],
        starting_weather: "salt fog".to_owned(),
        starting_hour: 8,
        starting_minute: 0,
    };

    let factions = vec![
        Faction {
            id: "faction:marrow_guild".to_owned(),
            name: "Marrow Guild".to_owned(),
            desire: "monopolize every drop of blue lantern-oil".to_owned(),
            method: "quiet buyouts and night-shift tap crews".to_owned(),
            leverage: "controls the only lamps that keep reef-fog at bay".to_owned(),
            aesthetic_tell: "indigo-stained fingers and brass oil vials".to_owned(),
            voice_pack: Some("harbor_guild".to_owned()),
            home_place_id: Some("place:salt_pier".to_owned()),
            influence: 70,
            relations: vec![FactionRelation {
                target_faction_id: "faction:tideward_watch".to_owned(),
                kind: FactionRelationKind::SecretlyInfiltrated,
                note: "Watch clerk Corin secretly passes patrol logs to the Guild.".to_owned(),
            }],
        },
        Faction {
            id: "faction:tideward_watch".to_owned(),
            name: "Tideward Watch".to_owned(),
            desire: "seal the cracked rib-vault before drowned dead spill out".to_owned(),
            method: "curfews, harbor chains, and toll checkpoints".to_owned(),
            leverage: "commands the sea-gate winches and bell-towers".to_owned(),
            aesthetic_tell: "tarred cloaks and copper storm-whistles".to_owned(),
            voice_pack: Some("watch_captain".to_owned()),
            home_place_id: Some("place:watch_tower".to_owned()),
            influence: 65,
            relations: vec![FactionRelation {
                target_faction_id: "faction:marrow_guild".to_owned(),
                kind: FactionRelationKind::ColdWar,
                note: "Both dread open street fighting during fog season.".to_owned(),
            }],
        },
    ];

    let fronts = vec![Front {
        id: "front:vault_breach".to_owned(),
        name: "The Cracked Rib-Vault".to_owned(),
        faction_id: "faction:marrow_guild".to_owned(),
        urgency: 0,
        portents: vec![
            GrimPortent {
                stage: 1,
                sign: "Blue pier lanterns flicker violet along the south bollards.".to_owned(),
                place_id: Some("place:salt_pier".to_owned()),
                fired: false,
            },
            GrimPortent {
                stage: 2,
                sign: "Marrow-tappers haul sealed iron casks through the fog at curfew.".to_owned(),
                place_id: Some("place:rib_vault".to_owned()),
                fired: false,
            },
            GrimPortent {
                stage: 3,
                sign: "The harbor sea-gate chains jam open as cold brine floods the lower docks."
                    .to_owned(),
                place_id: Some("place:watch_tower".to_owned()),
                fired: false,
            },
        ],
        impending_doom: "The guild shatters the inner marrow-seal and wakes the drowned fleet."
            .to_owned(),
        active: true,
        resolved_note: None,
    }];

    let clocks = vec![NarrativeClock {
        id: "clock:watch_alert".to_owned(),
        name: "Tideward Watch Alert".to_owned(),
        kind: ClockKind::Danger,
        segments: 4,
        filled: 0,
        on_fill_consequence: "Watch patrols ring the brass alarm bell and lock down Salt Pier."
            .to_owned(),
        place_id: Some("place:salt_pier".to_owned()),
        linked_front_id: Some("front:vault_breach".to_owned()),
        completed: false,
    }];

    let cast = vec![
        sample_npc(
            "npc:orrin_pike",
            "Orrin Pike",
            "place:salt_pier",
            Some("faction:marrow_guild"),
        ),
        sample_npc(
            "npc:kess_vale",
            "Kess Vale",
            "place:watch_tower",
            Some("faction:tideward_watch"),
        ),
    ];

    let secrets = vec![ForgedSecret {
        id: "secret:guild_seal_theft".to_owned(),
        subject_id: "npc:orrin_pike".to_owned(),
        text: "Orrin Pike hid the Watch's half of the brass seal inside a hollow oil cask."
            .to_owned(),
        known_by: vec!["npc:orrin_pike".to_owned()],
        reveal_conditions:
            "Inspect the marked oil casks on Salt Pier or confront Orrin with Watch logs."
                .to_owned(),
        place_id: Some("place:salt_pier".to_owned()),
        salience: 5,
    }];

    let bonds = vec![CharacterBond {
        from: "npc:orrin_pike".to_owned(),
        to: "npc:kess_vale".to_owned(),
        kind: "estranged_sibling".to_owned(),
        history: "They split after the last storm tide claimed their father's skiff.".to_owned(),
        public: false,
    }];

    let schedules = vec![
        NpcScheduleSlot {
            npc_id: "npc:orrin_pike".to_owned(),
            period: DayPeriod::Afternoon,
            place_id: "place:rib_vault".to_owned(),
            activity: "checking marrow tap gauges".to_owned(),
        },
        NpcScheduleSlot {
            npc_id: "npc:kess_vale".to_owned(),
            period: DayPeriod::Afternoon,
            place_id: "place:rib_vault".to_owned(),
            activity: "inspecting the cracked vault perimeter".to_owned(),
        },
    ];

    let encounters = vec![StoryEncounter {
        id: "enc:pier_toll".to_owned(),
        where_id: "place:salt_pier".to_owned(),
        kind: EncounterKind::Bargain,
        setup: "A guild factor bars the walkway with a blue-lit brazier.".to_owned(),
        stakes: "Passage to the rib-vault without triggering the Watch bell.".to_owned(),
        trigger: "The party approaches the oil-derrick gate.".to_owned(),
        escalation: "The factor signals the dockside lanterns to go dark.".to_owned(),
        resolution_paths: vec![
            "Bribe the factor with harbor script.".to_owned(),
            "Invoke the Salt Compact to force legal passage.".to_owned(),
        ],
        participants: vec!["npc:orrin_pike".to_owned()],
        battle_preset: None,
    }];

    let surprises = vec![StorySurprise {
        id: "surp:hollow_cask".to_owned(),
        kind: SurpriseKind::Twist,
        setup_scene: "place:salt_pier".to_owned(),
        foreshadowing: "One brass-banded oil cask rings dry when bumped by a cart.".to_owned(),
        reveal_scene: "place:rib_vault".to_owned(),
        trigger_condition: "The party pries open the guild's numbered supply casks.".to_owned(),
        truth_shift: "The missing half of the sea-gate seal was smuggled to the vault itself."
            .to_owned(),
        affected_characters: vec!["npc:orrin_pike".to_owned(), "npc:kess_vale".to_owned()],
    }];

    ForgedWorldBlueprint {
        charter,
        factions,
        fronts,
        clocks,
        cast,
        secrets,
        bonds,
        schedules,
        encounters,
        surprises,
        closing_questions: vec![
            "Who holds the brass sea-gate seal when the spring tide crests?".to_owned(),
            "Does the rift between Orrin and Kess heal or widen?".to_owned(),
        ],
        place_ids: vec![
            "place:salt_pier".to_owned(),
            "place:watch_tower".to_owned(),
            "place:rib_vault".to_owned(),
        ],
    }
}

#[test]
fn config_from_lookup_parses_defaults_overrides_and_clamps_invalid_values() {
    let default_cfg = NarrativeEngineConfig::from_lookup(&|_| None);
    assert_eq!(default_cfg, NarrativeEngineConfig::default());
    assert!(default_cfg.harvester_enabled);
    assert!(default_cfg.verifier_enabled);
    assert_eq!(default_cfg.pass2_timeout_ms, 8_000);
    assert_eq!(default_cfg.max_exchange_beats, 3);
    assert_eq!(default_cfg.transcript_tail, 8);
    assert_eq!(default_cfg.factions_count, 3);
    assert_eq!(default_cfg.fronts_count, 2);
    assert_eq!(default_cfg.history_eras_count, 3);
    assert_eq!(default_cfg.forge_places_min, 4);
    assert_eq!(default_cfg.forge_places_max, 7);
    assert_eq!(default_cfg.long_rest_front_ticks, 1);
    assert_eq!(default_cfg.travel_front_threshold_min, 120);
    assert_eq!(default_cfg.stall_turns_world_move, 4);
    assert_eq!(default_cfg.tension_decay_calm_turn, 5);
    assert!(default_cfg.world_clock_bridge);
    assert!(default_cfg.expressive_tts);
    assert_eq!(default_cfg.emotion_decay_turns, 4);

    let env: HashMap<&str, String> = HashMap::from([
        (HARVESTER_ENABLED_VARIABLE, "false".to_owned()),
        (HARVESTER_MODEL_VARIABLE, "  gpt-4.1-mini  ".to_owned()),
        (VERIFIER_ENABLED_VARIABLE, "0".to_owned()),
        (VERIFIER_MODEL_VARIABLE, "   ".to_owned()),
        (PASS2_TIMEOUT_MS_VARIABLE, "999999".to_owned()),
        (MAX_EXCHANGE_BEATS_VARIABLE, "99".to_owned()),
        (TRANSCRIPT_TAIL_VARIABLE, "1".to_owned()),
        (FACTIONS_COUNT_VARIABLE, "1".to_owned()),
        (FRONTS_COUNT_VARIABLE, "9".to_owned()),
        (HISTORY_ERAS_COUNT_VARIABLE, "bad_num".to_owned()),
        (FORGE_PLACES_MIN_VARIABLE, "7".to_owned()),
        (FORGE_PLACES_MAX_VARIABLE, "4".to_owned()),
        (LONG_REST_FRONT_TICKS_VARIABLE, "10".to_owned()),
        (TRAVEL_FRONT_THRESHOLD_MIN_VARIABLE, "5".to_owned()),
        (STALL_TURNS_WORLD_MOVE_VARIABLE, "1".to_owned()),
        (TENSION_DECAY_CALM_TURN_VARIABLE, "90".to_owned()),
        (WORLD_CLOCK_BRIDGE_VARIABLE, "off".to_owned()),
        (EXPRESSIVE_TTS_VARIABLE, "false".to_owned()),
        (EMOTION_DECAY_TURNS_VARIABLE, "99".to_owned()),
    ]);
    let cfg = NarrativeEngineConfig::from_lookup(&|key| env.get(key).cloned());
    assert!(!cfg.harvester_enabled);
    assert_eq!(cfg.harvester_model.as_deref(), Some("gpt-4.1-mini"));
    assert!(!cfg.verifier_enabled);
    assert_eq!(cfg.verifier_model, None);
    assert_eq!(cfg.pass2_timeout_ms, 30_000);
    assert_eq!(cfg.max_exchange_beats, 6);
    assert_eq!(cfg.transcript_tail, 4);
    assert_eq!(cfg.factions_count, 2);
    assert_eq!(cfg.fronts_count, 4);
    assert_eq!(cfg.history_eras_count, 3);
    assert_eq!(cfg.forge_places_min, 7);
    assert_eq!(cfg.forge_places_max, 7);
    assert_eq!(cfg.long_rest_front_ticks, 3);
    assert_eq!(cfg.travel_front_threshold_min, 30);
    assert_eq!(cfg.stall_turns_world_move, 2);
    assert_eq!(cfg.tension_decay_calm_turn, 25);
    assert!(!cfg.world_clock_bridge);
    assert!(!cfg.expressive_tts);
    assert_eq!(cfg.emotion_decay_turns, 20);

    let sanitized = NarrativeEngineConfig {
        pass2_timeout_ms: 100,
        forge_places_min: 8,
        forge_places_max: 4,
        harvester_model: Some("   ".to_owned()),
        emotion_decay_turns: 0,
        ..NarrativeEngineConfig::default()
    }
    .sanitized();
    assert_eq!(sanitized.pass2_timeout_ms, 1_500);
    assert_eq!(sanitized.forge_places_min, 8);
    assert_eq!(sanitized.forge_places_max, 8);
    assert_eq!(sanitized.harvester_model, None);
    assert_eq!(sanitized.emotion_decay_turns, 1);
}

#[test]
fn validate_forged_world_accepts_valid_blueprint_and_rejects_defects() {
    let valid = sample_forged_world();
    assert!(
        validate_forged_world(&valid).is_empty(),
        "valid forged blueprint should pass without issues"
    );
    assert!(CONTENT_SAFETY_DIRECTIVE.contains("SRD 5.2.1"));

    let mut broken = sample_forged_world();
    broken.secrets[0].known_by = vec!["npc:ghost_nobody".to_owned()];
    broken.secrets[0].reveal_conditions = "   ".to_owned();
    broken.bonds.push(CharacterBond {
        from: "npc:orrin_pike".to_owned(),
        to: "npc:orrin_pike".to_owned(),
        kind: "self".to_owned(),
        history: "Invalid self-bond.".to_owned(),
        public: true,
    });
    broken.fronts[0].faction_id = "faction:missing".to_owned();
    broken.fronts[0].portents.clear();
    broken.clocks[0].segments = 5;
    broken.encounters[0].resolution_paths.clear();
    broken.surprises[0].setup_scene = "place:rib_vault".to_owned();
    broken.surprises[0].reveal_scene = "place:salt_pier".to_owned();
    broken.charter.active_tension =
        "A rogue Beholder from Waterdeep threatens the harbor.".to_owned();

    let issues = validate_forged_world(&broken);
    assert!(issues.iter().any(|issue| matches!(
        issue,
        CoherenceIssue::UnknownCharacter { id, .. } if id == "npc:ghost_nobody"
    )));
    assert!(issues.iter().any(|issue| matches!(
        issue,
        CoherenceIssue::EmptyField {
            field: "reveal_conditions",
            ..
        }
    )));
    assert!(issues.iter().any(|issue| matches!(
        issue,
        CoherenceIssue::SelfBond { id } if id == "npc:orrin_pike"
    )));
    assert!(issues.iter().any(|issue| matches!(
        issue,
        CoherenceIssue::UnknownFaction { id, .. } if id == "faction:missing"
    )));
    assert!(issues.iter().any(|issue| matches!(
        issue,
        CoherenceIssue::MissingFrontPortents { front_id } if front_id == "front:vault_breach"
    )));
    assert!(issues.iter().any(|issue| matches!(
        issue,
        CoherenceIssue::InvalidClockSegments { segments: 5, .. }
    )));
    assert!(issues.iter().any(|issue| matches!(
        issue,
        CoherenceIssue::MissingResolutionPaths { encounter_id } if encounter_id == "enc:pier_toll"
    )));
    assert!(issues.iter().any(|issue| matches!(
        issue,
        CoherenceIssue::SurpriseRevealBeforeSetup { surprise_id, .. }
            if surprise_id == "surp:hollow_cask"
    )));
    assert!(issues.iter().any(|issue| matches!(
        issue,
        CoherenceIssue::ProhibitedIpReference { term, .. } if term == "beholder"
    )));
    assert!(issues.iter().any(|issue| matches!(
        issue,
        CoherenceIssue::ProhibitedIpReference { term, .. } if term == "waterdeep"
    )));
}

#[test]
fn turn_zero_commit_is_lossless_and_surfaces_history_callbacks_with_secret_isolation() {
    let blueprint = sample_forged_world();
    let mut graph = InMemoryFactGraph::new();
    let runtime = StoryRuntimeState::from_forged_world(
        blueprint,
        "place:salt_pier".to_owned(),
        &mut graph,
        1,
    );

    assert!(graph.entity("faction:marrow_guild").is_some());
    assert!(graph.entity("faction:tideward_watch").is_some());
    assert!(graph.entity("front:vault_breach").is_some());
    assert!(graph.entity("clock:watch_alert").is_some());
    assert!(graph.entity("npc:orrin_pike").is_some());
    assert!(graph.entity("npc:kess_vale").is_some());
    assert_eq!(graph.history_entries().len(), 2);

    let secret = graph
        .fact("secret:guild_seal_theft")
        .expect("forged secret must be committed");
    assert_eq!(secret.kind, FactKind::Secret);
    assert!(secret.reveal_conditions.is_some());

    assert!(
        graph
            .facts()
            .any(|fact| fact.kind == FactKind::History && fact.subject_id == "era:great_stranding")
    );
    assert!(
        graph
            .facts()
            .any(|fact| fact.kind == FactKind::Lore && fact.text.contains("gutter violet"))
    );
    assert!(graph.facts().any(|fact| {
        fact.kind == FactKind::Relationship && fact.text.contains("estranged_sibling")
    }));

    // Verify history callbacks surface in hybrid retrieval and secrets stay isolated by audience.
    let mem_cfg = MemoryEngineConfig::default();
    let party_pack = retrieve_context(
        &graph,
        &RetrievalQuery {
            audience: MemoryAudience::Party,
            query_text: "sky-whale marrow seepage on Salt Pier".to_owned(),
            query_embedding: None,
            current_place_id: Some("place:salt_pier".to_owned()),
            present_entity_ids: vec!["npc:orrin_pike".to_owned()],
            focus_entity_ids: Vec::new(),
            current_turn: 1,
            current_world_min: None,
        },
        &mem_cfg,
    );
    assert!(
        party_pack
            .history_callbacks
            .iter()
            .any(|entry| entry.id == "era:great_stranding")
    );
    assert!(
        !party_pack
            .pinned_facts
            .iter()
            .chain(party_pack.room_facts.iter())
            .any(|fact| fact.id == "secret:guild_seal_theft")
    );

    let orrin_pack = retrieve_context(
        &graph,
        &RetrievalQuery {
            audience: MemoryAudience::Npc("npc:orrin_pike".to_owned()),
            query_text: "brass seal".to_owned(),
            query_embedding: None,
            current_place_id: Some("place:salt_pier".to_owned()),
            present_entity_ids: vec!["npc:orrin_pike".to_owned()],
            focus_entity_ids: Vec::new(),
            current_turn: 1,
            current_world_min: None,
        },
        &mem_cfg,
    );
    assert!(
        orrin_pack
            .npc_beliefs
            .iter()
            .any(|belief| belief.claim.contains("hollow oil cask"))
    );

    let kess_pack = retrieve_context(
        &graph,
        &RetrievalQuery {
            audience: MemoryAudience::Npc("npc:kess_vale".to_owned()),
            query_text: "hollow oil cask brass seal".to_owned(),
            query_embedding: None,
            current_place_id: Some("place:watch_tower".to_owned()),
            present_entity_ids: vec!["npc:kess_vale".to_owned()],
            focus_entity_ids: Vec::new(),
            current_turn: 1,
            current_world_min: None,
        },
        &mem_cfg,
    );
    assert!(
        !kess_pack
            .pinned_facts
            .iter()
            .chain(kess_pack.room_facts.iter())
            .any(|fact| fact.id == "secret:guild_seal_theft")
    );

    // Director brief separates public info from DM-only secrets and unfired portents.
    let brief = runtime.render_director_brief();
    let public_json = brief["public"].to_string();
    let dm_json = brief["dm_only"].to_string();
    assert!(!public_json.contains("secretly_infiltrated"));
    assert!(!public_json.contains("drowned fleet"));
    assert!(dm_json.contains("secretly_infiltrated"));
    assert!(dm_json.contains("drowned fleet"));
}

#[test]
fn rest_and_travel_ticks_advance_fronts_and_move_only_offscreen_npcs() {
    let blueprint = sample_forged_world();
    let mut graph = InMemoryFactGraph::new();
    let mut runtime = StoryRuntimeState::from_forged_world(
        blueprint,
        "place:salt_pier".to_owned(),
        &mut graph,
        1,
    );
    let cfg = NarrativeEngineConfig::default();

    // 6-hour rest from 08:00 -> 14:00 (Afternoon):
    // - Kess Vale is off-screen at place:watch_tower -> moves to place:rib_vault.
    // - Orrin Pike is on-screen at place:salt_pier -> stays in place:salt_pier!
    // - Active front ticks by long_rest_front_ticks (1) -> stage 1 portent fires.
    let outcome =
        runtime.tick_world_time(360, Some("cold drizzle".to_owned()), &mut graph, &cfg, 2);
    assert_eq!(runtime.world_clock.hour, 14);
    assert_eq!(runtime.world_clock.period(), DayPeriod::Afternoon);
    assert_eq!(
        runtime.world_clock.to_logical_ticks(),
        runtime.world_clock.total_minutes() * 60
    );
    assert_eq!(
        runtime.world_clock.to_logical_time().ticks,
        runtime.world_clock.to_logical_ticks()
    );
    assert!(
        runtime
            .world_clock
            .plate_time_weather_line()
            .contains("14:00 (afternoon) - cold drizzle")
    );

    assert_eq!(outcome.moved_npcs.len(), 1);
    assert_eq!(outcome.moved_npcs[0].npc_id, "npc:kess_vale");
    assert_eq!(outcome.moved_npcs[0].to_place_id, "place:rib_vault");
    assert_eq!(
        graph
            .entity("npc:kess_vale")
            .and_then(|card| card.location_id.as_deref()),
        Some("place:rib_vault")
    );
    assert_eq!(
        graph
            .entity("npc:orrin_pike")
            .and_then(|card| card.location_id.as_deref()),
        Some("place:salt_pier")
    );

    assert_eq!(outcome.fired_portents.len(), 1);
    assert_eq!(outcome.fired_portents[0].stage, 1);
    assert!(!outcome.fired_portents[0].doom_triggered);
    assert!(graph.facts().any(|fact| fact.kind == FactKind::Event
        && fact.salience == 4
        && fact.text.contains("flicker violet")));
    assert!(!outcome.due_prompt_cues.is_empty());

    // Long travel (120m >= default threshold 120m) advances Front to stage 2.
    let travel_outcome = runtime.tick_world_time(120, None, &mut graph, &cfg, 3);
    assert_eq!(travel_outcome.fired_portents.len(), 1);
    assert_eq!(travel_outcome.fired_portents[0].stage, 2);

    // Calm 30-minute walk with no portents decays tension gently.
    let tension_before = runtime.steering.tension;
    let calm_outcome = runtime.tick_world_time(30, None, &mut graph, &cfg, 4);
    assert!(calm_outcome.fired_portents.is_empty());
    assert_eq!(
        runtime.steering.tension,
        tension_before.saturating_sub(cfg.tension_decay_calm_turn)
    );
}

#[test]
fn clock_fill_and_canon_gate_enforce_all_invariants_and_selective_verifier_trigger() {
    let blueprint = sample_forged_world();
    let mut graph = InMemoryFactGraph::new();
    let mut runtime = StoryRuntimeState::from_forged_world(
        blueprint,
        "place:salt_pier".to_owned(),
        &mut graph,
        1,
    );

    // Fill the 4-segment clock completely.
    assert!(
        runtime
            .apply_clock_delta("clock:watch_alert", 2, &mut graph, 2)
            .is_none()
    );
    let filled = runtime
        .apply_clock_delta("clock:watch_alert", 2, &mut graph, 3)
        .expect("clock must fill on segment 4");
    assert_eq!(filled.clock_id, "clock:watch_alert");
    assert!(runtime.clocks[0].completed);

    // Mark encounter resolved and spring surprise once.
    runtime.mark_encounter_resolved(
        "enc:pier_toll",
        "Party paid script to cross.",
        &mut graph,
        4,
    );
    assert!(runtime.steering.is_encounter_resolved("enc:pier_toll"));
    assert!(
        runtime
            .trigger_surprise("surp:hollow_cask", &mut graph, 5)
            .is_some()
    );
    assert!(
        runtime
            .trigger_surprise("surp:hollow_cask", &mut graph, 6)
            .is_none()
    );

    // Kill Orrin Pike in canonical graph.
    graph
        .apply_delta(FactDelta::SetEntityStatus {
            entity_id: "npc:orrin_pike".to_owned(),
            status: EntityStatus::Dead,
            reason: "fell into the harbor trench".to_owned(),
            turn: 6,
            world_min: runtime.world_clock.total_minutes(),
        })
        .unwrap();

    // Proposal attempting to resurrect dead Orrin across ALL three surfaces, teleport illegally,
    // stall the filled clock, and make an unresolved mechanical claim.
    let bad_proposal = DirectorProposal {
        narration: "Orrin laughs from the upper catwalk as you leap straight into the vault."
            .to_owned(),
        scene_npc_ids: vec!["npc:orrin_pike".to_owned()],
        occupant_npc_ids: vec!["npc:orrin_pike".to_owned()],
        npc_beat_intent: Some(NpcBeatIntent {
            speaker_id: "npc:orrin_pike".to_owned(),
            addressee_id: None,
            communicative_goal: "taunt the heroes".to_owned(),
            emotional_beat: "amused".to_owned(),
            granted_new_info: Vec::new(),
        }),
        target_place_id: Some("place:rib_vault".to_owned()),
        allowed_exit_ids: vec!["place:watch_tower".to_owned()],
        fact_deltas: Vec::new(),
        clock_deltas: vec![("clock:watch_alert".to_owned(), 1)],
        transition_reasons: Vec::new(),
        failed_roll_occurred: false,
        claimed_mechanical_outcomes: vec!["spell:fireball_cast".to_owned()],
        resolved_mechanical_outcomes: Vec::new(),
    };

    let verdict = CanonGate::validate(&graph, &runtime, &bad_proposal);
    assert!(!verdict.passed);
    let dead_violations: Vec<_> = verdict
        .violations
        .iter()
        .filter(|v| v.kind == GateViolationKind::DeadNpcResurrection)
        .collect();
    assert_eq!(
        dead_violations.len(),
        3,
        "must catch dead NPC in scene_npc_ids, occupant_npc_ids, AND npc_beat_intent.speaker_id"
    );
    assert!(
        verdict
            .violations
            .iter()
            .any(|v| v.kind == GateViolationKind::IllegalExit)
    );
    assert!(
        verdict
            .violations
            .iter()
            .any(|v| v.kind == GateViolationKind::FilledClockStall)
    );
    assert!(
        verdict
            .violations
            .iter()
            .any(|v| v.kind == GateViolationKind::UnresolvedMechanicalClaim)
    );

    // Clean normal turn passes and does NOT trigger semantic verifier.
    let clean_proposal = DirectorProposal {
        narration: "Fog curls over the pier as you head toward the Watch Tower.".to_owned(),
        scene_npc_ids: vec!["npc:kess_vale".to_owned()],
        occupant_npc_ids: vec!["npc:kess_vale".to_owned()],
        npc_beat_intent: Some(NpcBeatIntent {
            speaker_id: "npc:kess_vale".to_owned(),
            addressee_id: None,
            communicative_goal: "warn about the curfew".to_owned(),
            emotional_beat: "guarded".to_owned(),
            granted_new_info: Vec::new(),
        }),
        target_place_id: Some("place:watch_tower".to_owned()),
        allowed_exit_ids: vec!["place:watch_tower".to_owned()],
        fact_deltas: Vec::new(),
        clock_deltas: Vec::new(),
        transition_reasons: Vec::new(),
        failed_roll_occurred: false,
        claimed_mechanical_outcomes: vec!["check:perception_pass".to_owned()],
        resolved_mechanical_outcomes: vec!["check:perception_pass".to_owned()],
    };
    let clean_verdict = CanonGate::validate(&graph, &runtime, &clean_proposal);
    assert!(clean_verdict.passed);
    assert!(!clean_verdict.needs_semantic_verifier);
    assert!(clean_verdict.touched_secret_ids.is_empty());

    // Touching a secret or a failed roll triggers the semantic verifier.
    let secret_proposal = DirectorProposal {
        fact_deltas: vec![FactDelta::RevealSecret {
            fact_id: "secret:guild_seal_theft".to_owned(),
            to_entity_ids: vec!["hero:aria".to_owned()],
            turn: 7,
        }],
        ..clean_proposal.clone()
    };
    let secret_verdict = CanonGate::validate(&graph, &runtime, &secret_proposal);
    assert!(secret_verdict.passed);
    assert!(secret_verdict.needs_semantic_verifier);
    assert_eq!(
        secret_verdict.touched_secret_ids,
        vec!["secret:guild_seal_theft".to_owned()]
    );

    let failed_roll_proposal = DirectorProposal {
        failed_roll_occurred: true,
        ..clean_proposal
    };
    let roll_verdict = CanonGate::validate(&graph, &runtime, &failed_roll_proposal);
    assert!(roll_verdict.passed);
    assert!(roll_verdict.needs_semantic_verifier);
}

#[test]
fn archive_arc_for_sequel_carries_npc_fates_factions_and_open_promises_into_arc_two() {
    let blueprint = sample_forged_world();
    let mut graph = InMemoryFactGraph::new();
    let mut runtime = StoryRuntimeState::from_forged_world(
        blueprint,
        "place:salt_pier".to_owned(),
        &mut graph,
        1,
    );

    graph
        .apply_delta(FactDelta::SetEntityStatus {
            entity_id: "npc:orrin_pike".to_owned(),
            status: EntityStatus::Dead,
            reason: "sacrificed himself to jam the sea-gate".to_owned(),
            turn: 10,
            world_min: 900,
        })
        .unwrap();
    graph
        .assert_fact(NewFact {
            id: Some("promise:return_signet".to_owned()),
            kind: FactKind::Promise,
            text: "The party swore to return Kess Vale's father's compass from the deep reef."
                .to_owned(),
            subject_id: "npc:kess_vale".to_owned(),
            related_ids: Vec::new(),
            place_id: Some("place:watch_tower".to_owned()),
            witness_ids: vec!["npc:kess_vale".to_owned()],
            visibility: FactVisibility::Party,
            salience: 5,
            valid_from_world_min: 900,
            created_turn: 10,
            source_turn_seq: 10,
            reveal_conditions: None,
            embedding: None,
        })
        .unwrap();

    let handoff = runtime.archive_arc_for_sequel(
        "The Salt Seal",
        "The sea-gate held at heavy cost; Orrin fell while Kess took command of the Watch.",
        &mut graph,
        11,
    );

    assert_eq!(runtime.arc_number, 2);
    assert_eq!(handoff.next_arc_number, 2);
    assert_eq!(handoff.latest_arc.arc_number, 1);
    assert_eq!(handoff.latest_arc.fallen_npcs, vec!["npc:orrin_pike"]);
    assert_eq!(handoff.latest_arc.surviving_npcs, vec!["npc:kess_vale"]);
    assert!(
        handoff
            .unresolved_promises
            .iter()
            .any(|promise| promise.contains("compass"))
    );
    assert!(
        handoff
            .latest_arc
            .faction_shifts
            .iter()
            .any(|shift| shift.contains("Marrow Guild"))
    );
    assert!(
        graph
            .history_entries()
            .iter()
            .any(|entry| entry.id == "history:arc_1")
    );
}

#[test]
fn safe_npc_fallback_never_leaks_backstory_secrets_or_raw_emotional_beat() {
    let card = sample_npc(
        "npc:orrin_pike",
        "Orrin Pike",
        "place:salt_pier",
        Some("faction:marrow_guild"),
    );
    let poisoned_beat = "guarded; secret_code_hollow_cask_99182";
    let line = build_safe_npc_fallback(&card, poisoned_beat);

    assert!(line.contains("Orrin Pike"));
    assert!(!line.contains("secret_code_hollow_cask_99182"));
    assert!(!line.contains("Harbor Ledger"));
    assert!(!line.contains("smugglers"));
    assert!(!line.contains("monopoly"));

    let warm_line = build_safe_npc_fallback(&card, "warm");
    assert!(warm_line.contains("Orrin Pike"));
    assert_ne!(line, warm_line);

    let mut grieving_card = card;
    grieving_card.backstory_profile = Some(CharacterBackstoryProfile {
        formative_wound_or_loss: "SECRET_WOUND_771".to_owned(),
        coping_style: "SECRET_COPING_992".to_owned(),
        baseline_mood: EmotionalTone::Grieving,
        ..CharacterBackstoryProfile::default()
    });
    grieving_card.emotional_state = EmotionalState::from_baseline(EmotionalTone::Grieving);
    let grieving_line = build_safe_npc_fallback(&grieving_card, "unrecognized_secret_beat");
    assert!(grieving_line.contains("Orrin Pike"));
    assert!(grieving_line.contains("not easy to speak of"));
    assert!(!grieving_line.contains("SECRET_WOUND_771"));
    assert!(!grieving_line.contains("SECRET_COPING_992"));
    assert!(!grieving_line.contains("unrecognized_secret_beat"));
}

#[test]
fn forged_world_seeds_baseline_mood_and_calm_ticks_settle_acute_emotions() {
    let mut blueprint = sample_forged_world();
    blueprint.cast[0].backstory_profile = Some(CharacterBackstoryProfile {
        formative_wound_or_loss: "Lost his father's skiff in the storm tide.".to_owned(),
        core_drive_or_pride: "Keeps every pier lantern burning.".to_owned(),
        emotional_triggers: vec!["reckless harbor captains".to_owned()],
        coping_style: "retreats into terse ledger rules".to_owned(),
        speech_cadence: "clipped and dry".to_owned(),
        baseline_mood: EmotionalTone::Guarded,
    });

    let mut graph = InMemoryFactGraph::new();
    let mut runtime = StoryRuntimeState::from_forged_world(
        blueprint,
        "place:salt_pier".to_owned(),
        &mut graph,
        1,
    );

    let seeded = graph.entity("npc:orrin_pike").unwrap();
    assert_eq!(
        seeded.emotional_state.primary_emotion,
        EmotionalTone::Guarded
    );
    assert_eq!(seeded.emotional_state.intensity, 40);

    // Spike Orrin into Angry (60) at turn 2.
    graph
        .apply_delta(FactDelta::UpdateEntityEmotion {
            entity_id: "npc:orrin_pike".to_owned(),
            emotion: EmotionalTone::Angry,
            intensity: 60,
            underlying_feeling: Some("terrified of another harbor flood".to_owned()),
            triggered_by: Some("hero threatened the lantern tap".to_owned()),
            rapport_delta: -10,
            target_hero_id: None,
            hero_feeling: None,
            turn: 2,
        })
        .unwrap();

    let cfg = NarrativeEngineConfig::default(); // emotion_decay_turns = 4

    // Turn 5 (only 3 turns since shift at turn 2): must not decay yet.
    runtime.current_turn = 5;
    let _ = runtime.tick_world_time(15, None, &mut graph, &cfg, 5);
    let turn5 = graph.entity("npc:orrin_pike").unwrap();
    assert_eq!(turn5.emotional_state.primary_emotion, EmotionalTone::Angry);
    assert_eq!(turn5.emotional_state.intensity, 60);

    // Turn 6 (4 turns since shift): decays 60 -> 45.
    runtime.current_turn = 6;
    let _ = runtime.tick_world_time(15, None, &mut graph, &cfg, 6);
    let turn6 = graph.entity("npc:orrin_pike").unwrap();
    assert_eq!(turn6.emotional_state.primary_emotion, EmotionalTone::Angry);
    assert_eq!(turn6.emotional_state.intensity, 45);

    // Turn 7: decays 45 -> 35 and returns to Guarded baseline with trigger cleared.
    runtime.current_turn = 7;
    let _ = runtime.tick_world_time(15, None, &mut graph, &cfg, 7);
    let turn7 = graph.entity("npc:orrin_pike").unwrap();
    assert_eq!(
        turn7.emotional_state.primary_emotion,
        EmotionalTone::Guarded
    );
    assert_eq!(turn7.emotional_state.intensity, 35);
    assert_eq!(turn7.emotional_state.triggered_by, None);
}

#[test]
fn closed_enums_roundtrip_keys_and_clock_and_world_clock_edge_cases() {
    for period in DayPeriod::ALL {
        assert_eq!(DayPeriod::from_key(period.key()), Some(period));
    }
    for kind in FactionRelationKind::ALL {
        assert_eq!(FactionRelationKind::from_key(kind.key()), Some(kind));
    }
    for kind in ClockKind::ALL {
        assert_eq!(ClockKind::from_key(kind.key()), Some(kind));
    }
    for kind in GateViolationKind::ALL {
        assert_eq!(GateViolationKind::from_key(kind.key()), Some(kind));
    }

    let mut clock = WorldClock::new(1, 23, 30, "gale");
    let step = clock.advance(60, None);
    assert_eq!(clock.day, 2);
    assert_eq!(clock.hour, 0);
    assert_eq!(clock.minute, 30);
    assert_eq!(step.days_elapsed, 1);
    assert!(step.period_changed);
    assert_eq!(clock.period(), DayPeriod::LateNight);
}
