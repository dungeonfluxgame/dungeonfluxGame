//! Deterministic ID helpers and canonical `df_model::checkpoint::Checkpoint` assembly from story state.

use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};

use df_model::checkpoint::{
    AcceptedDecision, ActivityWindow as CheckpointActivityWindow, AssetKind, AssetReference,
    AudienceScope, Basis, CHECKPOINT_SCHEMA, CanonicalPack, Checkpoint, CheckpointLimits,
    CheckpointPins, ContentDigest, ContentPins, ContentReference, ContinuityState, EntityId,
    EnvironmentalState, ExecutionMode, FactId, FactValue, GameFact, GameState, LogicalTime,
    MembershipLink, NarrativeState, Position, RecordId, RecoveryState, ReferenceInventory,
    RulesMode, RulesPins, SceneIdentityRevision, ScheduledEvent, TempoState, VisualBible,
    WorldEntity,
};
use df_types::{
    BuildIdentity, MemberId, OperationId, RecoveryEpoch, RevisionLabel, RunId, SessionId,
    SessionRevision,
};

use super::types::{
    MAX_OUTPUT_BYTES, MAX_WORLD_RECORDS, PACKAGE_LABEL, SeatExperiencePrefs, StoryEnvDelta,
    StoryWorldEvent, WorldExperienceError, WorldExperienceState,
};
use crate::persona::story::Story;

pub(super) struct PreparedCheckpoint<'a> {
    pub(super) checkpoint: Checkpoint,
    pub(super) pins: CheckpointPins,
    pub(super) basis: Basis,
    pub(super) current_time: LogicalTime,
    pub(super) target_time: LogicalTime,
    pub(super) target_tick: u64,
    pub(super) session: SessionId,
    pub(super) run: RunId,
    pub(super) revision: SessionRevision,
    pub(super) policy_ref: ContentReference,
    pub(super) pacing_policy_ref: ContentReference,
    pub(super) spotlight_policy_ref: ContentReference,
    pub(super) hook_def: ContentReference,
    pub(super) seed_fact_id: FactId,
    pub(super) seats: Vec<String>,
    pub(super) primary_seat: String,
    pub(super) place_id_to_name: BTreeMap<EntityId, String>,
    pub(super) npc_id_to_name: BTreeMap<EntityId, String>,
    pub(super) event_id_to_story: BTreeMap<RecordId, &'a StoryWorldEvent>,
    pub(super) schedule_dest_storage: Vec<(
        RecordId,
        ContentReference,
        EntityId,
        Option<EntityId>,
        EntityId,
    )>,
    pub(super) env_delta_storage: Vec<(
        EnvironmentalState,
        EnvironmentalState,
        SceneIdentityRevision,
        String,
        String,
        String,
    )>,
}

fn deterministic_bytes(domain: &str, key: &str) -> [u8; 16] {
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    hasher.update([0]);
    hasher.update(key.as_bytes());
    let digest = hasher.finalize();
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    if out.iter().all(|byte| *byte == 0) {
        out[0] = 1;
    }
    out
}

fn deterministic_digest(domain: &str, key: &str) -> ContentDigest {
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    hasher.update([0]);
    hasher.update(key.as_bytes());
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest[..32]);
    ContentDigest(out)
}

fn entity_id(domain: &str, key: &str) -> EntityId {
    EntityId::from_bytes(&deterministic_bytes(domain, key)).expect("nonzero deterministic id")
}

pub(super) fn record_id(domain: &str, key: &str) -> RecordId {
    RecordId::from_bytes(&deterministic_bytes(domain, key)).expect("nonzero deterministic id")
}

pub(super) fn member_id(key: &str) -> MemberId {
    MemberId::from_bytes(&deterministic_bytes("member", key)).expect("nonzero deterministic id")
}

fn fact_id(domain: &str, key: &str) -> FactId {
    FactId::from_bytes(&deterministic_bytes(domain, key)).expect("nonzero deterministic id")
}

pub(super) fn operation_id(domain: &str, key: &str) -> OperationId {
    OperationId::from_bytes(&deterministic_bytes(domain, key)).expect("nonzero deterministic id")
}

fn safe_label(prefix: &str, raw: &str) -> RevisionLabel {
    let mut sanitized = String::with_capacity(prefix.len() + 1 + raw.len().min(48));
    sanitized.push_str(prefix);
    sanitized.push(':');
    for byte in raw.bytes().take(48) {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/') {
            sanitized.push(char::from(byte));
        } else {
            sanitized.push('_');
        }
    }
    if sanitized.ends_with(':') {
        sanitized.push_str("default");
    }
    RevisionLabel::new(Some(&sanitized)).expect("sanitized label is valid")
}

fn content_ref(entry: &str) -> ContentReference {
    ContentReference {
        package: RevisionLabel::new(Some(PACKAGE_LABEL)).expect("static package label"),
        entry: safe_label("entry", entry),
    }
}

fn build_pins() -> Result<CheckpointPins, WorldExperienceError> {
    let label = |text: &str| RevisionLabel::new(Some(text)).expect("static label");
    let build = BuildIdentity::new(
        Some("table-host-source"),
        Some("table-host-native"),
        Some("table-host-wasm"),
        Some("table-host-config"),
        Some("table-host-content"),
    )
    .map_err(|_| WorldExperienceError::BuildIdentity)?;
    Ok(CheckpointPins {
        rules: RulesPins {
            mode: RulesMode::Standard2024,
            ruleset: label("srd-2024"),
            catalog: label("table-catalog"),
            catalog_digest: deterministic_digest("pins", "catalog"),
            source_manifest: label("table-manifest"),
            source_manifest_digest: deterministic_digest("pins", "manifest"),
            handler: label("table-handler"),
            handler_digest: deterministic_digest("pins", "handler"),
        },
        content: ContentPins {
            content: label("table-story-content"),
            content_digest: deterministic_digest("pins", "content"),
            package: label(PACKAGE_LABEL),
            package_digest: deterministic_digest("pins", "package"),
        },
        build,
    })
}

fn story_seats(story: &Story) -> Vec<String> {
    let mut seats: Vec<String> = story
        .characters
        .iter()
        .filter(|character| character.is_player())
        .map(|character| character.id.clone())
        .collect();
    for seat in story.world_experience.seat_preferences.keys() {
        if !seats.contains(seat) {
            seats.push(seat.clone());
        }
    }
    for record in &story.world_experience.seat_activity {
        if !seats.contains(&record.seat_id) {
            seats.push(record.seat_id.clone());
        }
    }
    if seats.is_empty() {
        seats.push("table_host".to_owned());
    }
    seats
}

pub(super) fn seat_prefs(state: &WorldExperienceState, seat_id: &str) -> SeatExperiencePrefs {
    state
        .seat_preferences
        .get(seat_id)
        .cloned()
        .unwrap_or_default()
}

pub(super) fn build_checkpoint<'a>(
    story: &'a Story,
    advance_ticks: u64,
) -> Result<PreparedCheckpoint<'a>, WorldExperienceError> {
    let wx = &story.world_experience;
    let current_tick = wx.logical_ticks;
    let target_tick = current_tick.saturating_add(advance_ticks);
    let current_time = LogicalTime {
        ticks: current_tick,
        ticks_per_second: 1,
    };
    let target_time = LogicalTime {
        ticks: target_tick,
        ticks_per_second: 1,
    };
    let pins = build_pins()?;
    let session = SessionId::from_bytes(&deterministic_bytes("session", &story.title))
        .expect("nonzero session id");
    let run = RunId::from_bytes(&deterministic_bytes("run", &story.title)).expect("nonzero run id");
    let revision = SessionRevision::new(
        RecoveryEpoch::new(1).expect("epoch 1"),
        wx.revision_sequence.max(1),
    );
    let basis = Basis {
        session,
        run,
        revision,
    };

    let policy_ref = content_ref("world-policy");
    let pacing_policy_ref = content_ref("pacing-policy");
    let spotlight_policy_ref = content_ref("spotlight-policy");
    let place_def = content_ref("story-scene");
    let npc_def = content_ref("story-npc");
    let narrative_def = content_ref("story-narrative");
    let tempo_def = content_ref("story-tempo");
    let hook_def = content_ref("spotlight-hook");
    let pack_def = content_ref("story-pack");

    let mut content_inventory: Vec<ContentReference> = vec![
        policy_ref.clone(),
        pacing_policy_ref.clone(),
        spotlight_policy_ref.clone(),
        place_def.clone(),
        npc_def.clone(),
        narrative_def.clone(),
        tempo_def.clone(),
        hook_def.clone(),
        pack_def.clone(),
    ];
    let mut asset_inventory: Vec<AssetReference> = Vec::new();
    let mut entities: Vec<WorldEntity> = Vec::new();
    let mut entity_ids_seen: BTreeSet<EntityId> = BTreeSet::new();
    let mut place_id_to_name: BTreeMap<EntityId, String> = BTreeMap::new();
    let mut npc_id_to_name: BTreeMap<EntityId, String> = BTreeMap::new();

    // 1. Register scenes as location entities + geometry revisions + current environmental state.
    let mut scene_names: Vec<String> = story.scenes.iter().map(|s| s.id.clone()).collect();
    for event in &wx.world_events {
        if let Some(from) = &event.from_place
            && !scene_names.contains(from)
        {
            scene_names.push(from.clone());
        }
        if let Some(to) = &event.to_place
            && !scene_names.contains(to)
        {
            scene_names.push(to.clone());
        }
    }
    for delta in &wx.pending_env_deltas {
        if !scene_names.contains(&delta.place) {
            scene_names.push(delta.place.clone());
        }
    }
    if scene_names.is_empty() {
        scene_names.push("opening_scene".to_owned());
    }

    let mut environment_states: Vec<EnvironmentalState> = Vec::new();
    let mut scene_revisions: Vec<SceneIdentityRevision> = Vec::new();
    for place in &scene_names {
        let loc_id = entity_id("place", place);
        if entity_ids_seen.insert(loc_id) {
            place_id_to_name.insert(loc_id, place.clone());
            entities.push(WorldEntity {
                id: loc_id,
                definition: place_def.clone(),
                location: None,
                position: Some(Position { x: 0, y: 0, z: 0 }),
                identity_revision: safe_label("scene", place),
            });
            let current_cond = wx
                .environments
                .get(place)
                .map(String::as_str)
                .unwrap_or("calm");
            let current_cond_ref = content_ref(&format!("env-{current_cond}"));
            if !content_inventory.contains(&current_cond_ref) {
                content_inventory.push(current_cond_ref.clone());
            }
            environment_states.push(EnvironmentalState {
                location: loc_id,
                definition: current_cond_ref,
                change_facts: Vec::new(),
            });
            let geom_asset = AssetReference {
                kind: AssetKind::TacticalGeometry,
                key: safe_label("geom", place),
                digest: deterministic_digest("geom", place),
                byte_length: 1,
            };
            asset_inventory.push(geom_asset.clone());
            scene_revisions.push(SceneIdentityRevision {
                scene: loc_id,
                revision: safe_label("scene-rev", place),
                source_facts: Vec::new(),
                geometry: geom_asset,
                canonical_pack: RevisionLabel::new(Some("table-pack")).expect("static label"),
            });
        }
    }

    // 2. Register NPCs as world entities with their current off-screen location.
    let mut npc_names: Vec<String> = story
        .characters
        .iter()
        .filter(|character| !character.is_player())
        .map(|character| character.id.clone())
        .collect();
    for npc in wx.npc_locations.keys() {
        if !npc_names.contains(npc) {
            npc_names.push(npc.clone());
        }
    }
    for event in &wx.world_events {
        if let Some(npc) = &event.npc_id
            && !npc_names.contains(npc)
        {
            npc_names.push(npc.clone());
        }
    }
    for npc in &npc_names {
        let ent_id = entity_id("npc", npc);
        if entity_ids_seen.insert(ent_id) {
            npc_id_to_name.insert(ent_id, npc.clone());
            let loc = wx
                .npc_locations
                .get(npc)
                .map(|place| entity_id("place", place));
            entities.push(WorldEntity {
                id: ent_id,
                definition: npc_def.clone(),
                location: loc,
                position: None,
                identity_revision: safe_label("npc", npc),
            });
        }
    }

    // 3. Register seats as members and build checkpoint activity windows for
    // `df-experience::pacing`.
    let seats = story_seats(story);
    let primary_seat = seats[0].clone();
    let members: Vec<MembershipLink> = seats
        .iter()
        .map(|seat| MembershipLink {
            member: member_id(seat),
            character: None,
        })
        .collect();

    // Seed fact for grounding hooks and pacing activity windows.
    let seed_fact_id = fact_id("seed", &story.title);
    let seed_op = operation_id("seed", &story.title);
    let mut facts: Vec<GameFact> = vec![GameFact {
        id: seed_fact_id,
        revision,
        operation: seed_op,
        ordinal: 0,
        cause: None,
        audience: AudienceScope::Shared,
        value: FactValue::ContentEvent {
            definition: narrative_def.clone(),
            subjects: vec![entities[0].id],
        },
    }];
    let mut decisions: Vec<AcceptedDecision> = vec![AcceptedDecision {
        operation: seed_op,
        revision,
        facts: vec![seed_fact_id],
        draws: Vec::new(),
        effects: Vec::new(),
        source_policy: RevisionLabel::new(Some("table-story")).expect("static label"),
        semantic_output: None,
    }];

    // 4. Register pending world events as `ScheduledEvent`s + admitted NPC schedule destinations.
    let mut schedules: Vec<ScheduledEvent> = Vec::new();
    let mut event_id_to_story: BTreeMap<RecordId, &'a StoryWorldEvent> = BTreeMap::new();
    let mut schedule_dest_storage: Vec<(
        RecordId,
        ContentReference,
        EntityId,
        Option<EntityId>,
        EntityId,
    )> = Vec::new();
    for event in wx.world_events.iter().filter(|event| !event.fired) {
        let rec_id = record_id("world-event", &event.id);
        let ev_def = content_ref(&format!("event-{}", event.id));
        if !content_inventory.contains(&ev_def) {
            content_inventory.push(ev_def.clone());
        }
        let subject_entity = event
            .npc_id
            .as_deref()
            .map(|npc| entity_id("npc", npc))
            .unwrap_or(entities[0].id);
        schedules.push(ScheduledEvent {
            id: rec_id,
            entity: subject_entity,
            due: LogicalTime {
                ticks: event.due_tick,
                ticks_per_second: 1,
            },
            definition: ev_def.clone(),
        });
        event_id_to_story.insert(rec_id, event);
        if let (Some(npc), Some(to_place)) = (&event.npc_id, &event.to_place) {
            let expected_loc = event
                .from_place
                .as_deref()
                .map(|from| entity_id("place", from))
                .or_else(|| wx.npc_locations.get(npc).map(|p| entity_id("place", p)));
            schedule_dest_storage.push((
                rec_id,
                ev_def,
                entity_id("npc", npc),
                expected_loc,
                entity_id("place", to_place),
            ));
        }
    }

    // 5. Register due environmental deltas with accepted ContentEvent facts for
    //    `df_world::stage_environmental_delta`.
    let mut due_env_deltas: Vec<&StoryEnvDelta> = Vec::new();
    let mut seen_env_places: BTreeSet<&str> = BTreeSet::new();
    for delta in wx
        .pending_env_deltas
        .iter()
        .filter(|delta| !delta.applied && delta.due_tick <= target_tick)
    {
        if seen_env_places.insert(delta.place.as_str()) {
            due_env_deltas.push(delta);
        }
    }

    let mut env_delta_storage: Vec<(
        EnvironmentalState,
        EnvironmentalState,
        SceneIdentityRevision,
        String,
        String,
        String,
    )> = Vec::new();
    for (idx, delta) in due_env_deltas.iter().enumerate() {
        let loc_id = entity_id("place", &delta.place);
        let next_def = content_ref(&format!("env-{}", delta.condition));
        if !content_inventory.contains(&next_def) {
            content_inventory.push(next_def.clone());
        }
        let delta_fact_id = fact_id(
            "env-delta",
            &format!("{}:{}:{}", delta.place, delta.condition, idx),
        );
        let delta_op = operation_id(
            "env-delta",
            &format!("{}:{}:{}", delta.place, delta.condition, idx),
        );
        facts.push(GameFact {
            id: delta_fact_id,
            revision,
            operation: delta_op,
            ordinal: 0,
            cause: Some(seed_fact_id),
            audience: AudienceScope::Shared,
            value: FactValue::ContentEvent {
                definition: next_def.clone(),
                subjects: vec![loc_id],
            },
        });
        decisions.push(AcceptedDecision {
            operation: delta_op,
            revision,
            facts: vec![delta_fact_id],
            draws: Vec::new(),
            effects: Vec::new(),
            source_policy: RevisionLabel::new(Some("table-env")).expect("static label"),
            semantic_output: None,
        });
        if let (Some(expected_env), Some(scene_rev)) = (
            environment_states.iter().find(|env| env.location == loc_id),
            scene_revisions.iter().find(|rev| rev.scene == loc_id),
        ) {
            let previous_condition = wx
                .environments
                .get(&delta.place)
                .cloned()
                .unwrap_or_else(|| "calm".to_owned());
            let mut replacement = expected_env.clone();
            replacement.definition = next_def;
            replacement.change_facts.push(delta_fact_id);
            env_delta_storage.push((
                expected_env.clone(),
                replacement,
                scene_rev.clone(),
                delta.place.clone(),
                previous_condition,
                delta.condition.clone(),
            ));
        }
    }

    // 6. Build checkpoint activity windows for pacing.
    let activity_windows: Vec<CheckpointActivityWindow> = seats
        .iter()
        .map(|seat| {
            let prefs = seat_prefs(wx, seat);
            let observed =
                if wx.fatigue_beats > 0 || !wx.seat_activity.is_empty() || advance_ticks > 0 {
                    vec![seed_fact_id]
                } else {
                    Vec::new()
                };
            CheckpointActivityWindow {
                member: member_id(seat),
                started: LogicalTime {
                    ticks: 0,
                    ticks_per_second: 1,
                },
                ends: current_time,
                observed_facts: observed,
                spotlight_opt_in: prefs.opted_in,
            }
        })
        .collect();

    let state = GameState {
        mode: ExecutionMode::Live,
        logical_time: current_time,
        members,
        entities,
        characters: Vec::new(),
        resources: Vec::new(),
        inventory: Vec::new(),
        facts,
        draws: Vec::new(),
        decisions,
        pending: Vec::new(),
        intents: Vec::new(),
        timers: Vec::new(),
        active_effects: Vec::new(),
        knowledge: Vec::new(),
        beliefs: Vec::new(),
        memories: Vec::new(),
        schedules,
        threats: Vec::new(),
        relationships: Vec::new(),
        conversations: Vec::new(),
        obligations: Vec::new(),
        narrative: NarrativeState {
            definition: narrative_def,
            active_beats: Vec::new(),
            completed_beats: Vec::new(),
            open_threads: Vec::new(),
            accepted_facts: vec![seed_fact_id],
            remaining_budget: 0,
        },
        encounters: Vec::new(),
        activity: activity_windows,
        tempo: TempoState {
            policy: tempo_def,
            presentation_ticks: wx.presentation_ticks,
            intensity: i64::from(story.steering.tension),
            inertia: 0,
            fatigue: vec![(pacing_policy_ref.clone(), wx.fatigue_beats)],
        },
        presentation: Vec::new(),
        continuity: ContinuityState {
            creation: Vec::new(),
            simulation: Vec::new(),
            catch_up: None,
            environment: environment_states,
            travel: Vec::new(),
            witnesses: Vec::new(),
            rumors: Vec::new(),
            journal: Vec::new(),
            summaries: Vec::new(),
            retrieval: Vec::new(),
            retrieved: Vec::new(),
            consolidation: Vec::new(),
            npcs: Vec::new(),
            hooks: Vec::new(),
            arcs: Vec::new(),
            remote: None,
            presence: Vec::new(),
            audio: None,
            private_offers: Vec::new(),
            knowledge_cues: Vec::new(),
            moments: Vec::new(),
            demands: Vec::new(),
            asset_jobs: Vec::new(),
            asset_dependencies: Vec::new(),
            canonical_packs: vec![CanonicalPack {
                revision: RevisionLabel::new(Some("table-pack")).expect("static label"),
                digest: deterministic_digest("pack", "table-pack"),
                bible: VisualBible {
                    revision: RevisionLabel::new(Some("table-bible")).expect("static label"),
                    definition: pack_def,
                    palette: Vec::new(),
                    style: "table-story".to_owned(),
                    references: Vec::new(),
                },
                identities: Vec::new(),
            }],
            shots: Vec::new(),
            prefetch: None,
            scenes: scene_revisions,
            item_origins: Vec::new(),
            bookends: Vec::new(),
            exports: Vec::new(),
            critical_cues: Vec::new(),
            content_candidates: Vec::new(),
            content_admissions: Vec::new(),
            recovery: RecoveryState {
                origin: None,
                retired_epochs: Vec::new(),
                lost_ranges: Vec::new(),
                suppression_generation: 0,
                redacted_records: Vec::new(),
                unavailable_sources: Vec::new(),
            },
        },
    };

    let inventory = ReferenceInventory {
        rules: &[],
        content: &content_inventory,
        resources: &[],
        assets: &asset_inventory,
    };
    let checkpoint_limits = CheckpointLimits {
        maximum_records: MAX_WORLD_RECORDS,
        maximum_text_bytes: 512,
        maximum_total_text_bytes: 16_384,
        maximum_retained_bytes: MAX_OUTPUT_BYTES,
    };
    let checkpoint = Checkpoint::new(
        CHECKPOINT_SCHEMA,
        basis,
        pins.clone(),
        state,
        inventory,
        checkpoint_limits,
    )
    .map_err(WorldExperienceError::Checkpoint)?;

    Ok(PreparedCheckpoint {
        checkpoint,
        pins,
        basis,
        current_time,
        target_time,
        target_tick,
        session,
        run,
        revision,
        policy_ref,
        pacing_policy_ref,
        spotlight_policy_ref,
        hook_def,
        seed_fact_id,
        seats,
        primary_seat,
        place_id_to_name,
        npc_id_to_name,
        event_id_to_story,
        schedule_dest_storage,
        env_delta_storage,
    })
}
