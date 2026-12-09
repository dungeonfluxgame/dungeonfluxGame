//! Live bridge wiring `df-world` and `df-experience` into `df-table-host` story turns.
//!
//! Translates a [`Story`]'s persisted [`WorldExperienceState`] into a validated canonical
//! `df_model::checkpoint::Checkpoint`, evaluates:
//! - `df_world::select_due_events` for scheduled world events due at the target logical tick,
//! - `df_world::stage_schedule_advancement` for off-screen NPC location movements,
//! - `df_world::stage_environmental_delta` for scene environmental condition transitions,
//! - `df_experience::window::ActivityWindow`, `df_experience::cooldown::RefusalMemory`, and
//!   `df_experience::spotlight::recommend` for voluntary seat spotlight fairness, and
//! - `df_experience::pacing::recommend` for macro story pacing suggestions.
//!
//! Everything here is pure and deterministic: no wall-clock reads, no I/O, and no string or
//! keyword gameplay matching.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use df_experience::cooldown::{RefusalError, RefusalMemory, RefusalScope};
use df_experience::pacing::{
    self, NoInterventionReason, PacingError, PacingLimits, PacingOutcome, PacingPolicy,
    PacingPreferences, PacingRequest, PacingSuggestion,
};
use df_experience::spotlight::{
    self, SpotlightCandidate, SpotlightError, SpotlightLimits, SpotlightParticipant,
    SpotlightReason, SpotlightRequest,
};
use df_experience::window::{
    AcceptedActivity, ActivityWindow as ExperienceActivityWindow, ActivityWindowLimits, WindowError,
};
use df_model::checkpoint::{
    AcceptedDecision, ActivityWindow as CheckpointActivityWindow, AssetKind, AssetReference,
    AudienceScope, Basis, CHECKPOINT_SCHEMA, CanonicalPack, CharacterHook, Checkpoint,
    CheckpointError, CheckpointLimits, CheckpointPins, ContentDigest, ContentPins,
    ContentReference, ContinuityState, EntityId, EnvironmentalState, ExecutionMode, FactId,
    FactValue, GameFact, GameState, LogicalTime, MembershipLink, NarrativeState, Position,
    PresenceKind, RecordId, RecoveryState, ReferenceInventory, RulesMode, RulesPins,
    SceneIdentityRevision, ScheduledEvent, TempoState, VisualBible, WorldEntity,
};
use df_types::{
    BuildIdentity, MemberId, OperationId, RecoveryEpoch, RevisionLabel, RunId, SessionId,
    SessionRevision,
};
use df_world::{
    AdmittedEnvironmentalChange, AdmittedScheduleDestination, DueSelectionError,
    DueSelectionLimits, DueSelectionRequest, EnvironmentalDeltaError, EnvironmentalDeltaLimits,
    ScheduleAdvancementError, ScheduleAdvancementLimits, select_due_events,
    stage_environmental_delta, stage_schedule_advancement,
};

use super::story::Story;

/// Logical seconds advanced per story narration beat when no explicit duration is supplied.
pub(crate) const BEAT_DURATION_TICKS: u64 = 60;

/// Rolling spotlight activity horizon in logical seconds (30 minutes of story clock).
pub(crate) const SPOTLIGHT_HORIZON_SECS: u64 = 1_800;

/// Cooldown duration after a player explicitly declines a voluntary spotlight opportunity.
pub(crate) const SPOTLIGHT_DECLINE_COOLDOWN_SECS: u64 = 300;

/// Suggested rest threshold in logical seconds (45 minutes of active story clock).
pub(crate) const PACING_REST_AFTER_SECS: u64 = 2_700;

/// Tension threshold (`story.steering.tension`) at which macro pacing suggests lowering intensity.
pub(crate) const PACING_LOWER_INTENSITY_AT: i64 = 70;

/// Beat fatigue count at which macro pacing suggests lowering intensity.
pub(crate) const PACING_LOWER_AFTER_FATIGUE: u64 = 8;

const SPOTLIGHT_TTL_SECS: u64 = 120;
const DUE_SELECTION_DEADLINE_SECS: u64 = 5;
const MAX_WORLD_RECORDS: usize = 512;
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const PACKAGE_LABEL: &str = "df-table-host-story";

fn default_true() -> bool {
    true
}

fn default_one() -> u64 {
    1
}

/// A scheduled world event evaluated by `df_world::select_due_events` and (when `npc_id` and
/// `to_place` are present) `df_world::stage_schedule_advancement`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryWorldEvent {
    pub id: String,
    pub label: String,
    pub due_tick: u64,
    #[serde(default)]
    pub npc_id: Option<String>,
    #[serde(default)]
    pub from_place: Option<String>,
    #[serde(default)]
    pub to_place: Option<String>,
    #[serde(default)]
    pub fired: bool,
}

/// A scheduled environmental condition change at a scene, evaluated by
/// `df_world::stage_environmental_delta`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryEnvDelta {
    pub place: String,
    pub condition: String,
    pub due_tick: u64,
    #[serde(default)]
    pub applied: bool,
}

/// One committed player seat turn recorded for `df_experience::window::ActivityWindow`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeatActivityRecord {
    pub seat_id: String,
    pub tick: u64,
    pub event_seq: u64,
}

/// One explicit voluntary spotlight decline recorded for `df_experience::cooldown::RefusalMemory`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeatDeclineRecord {
    pub seat_id: String,
    pub opportunity_seq: u64,
    pub declined_at_tick: u64,
}

/// Per-seat voluntary spotlight and pacing accessibility preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeatExperiencePrefs {
    #[serde(default = "default_true")]
    pub opted_in: bool,
    #[serde(default = "default_true")]
    pub allow_pacing: bool,
    #[serde(default)]
    pub quiet: bool,
    #[serde(default)]
    pub reduced_motion: bool,
    #[serde(default)]
    pub away: bool,
    #[serde(default = "default_one")]
    pub consent_generation: u64,
}

impl Default for SeatExperiencePrefs {
    fn default() -> Self {
        Self {
            opted_in: true,
            allow_pacing: true,
            quiet: false,
            reduced_motion: false,
            away: false,
            consent_generation: 1,
        }
    }
}

/// Play-time world clock, off-screen schedules, environmental conditions, and seat experience
/// state persisted alongside a [`Story`] and cleared on story reset.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldExperienceState {
    #[serde(default)]
    pub logical_ticks: u64,
    #[serde(default)]
    pub revision_sequence: u64,
    #[serde(default)]
    pub presentation_ticks: u64,
    #[serde(default)]
    pub fatigue_beats: u64,
    #[serde(default)]
    pub world_events: Vec<StoryWorldEvent>,
    #[serde(default)]
    pub npc_locations: BTreeMap<String, String>,
    #[serde(default)]
    pub environments: BTreeMap<String, String>,
    #[serde(default)]
    pub pending_env_deltas: Vec<StoryEnvDelta>,
    #[serde(default)]
    pub seat_activity: Vec<SeatActivityRecord>,
    #[serde(default)]
    pub seat_declines: Vec<SeatDeclineRecord>,
    #[serde(default)]
    pub seat_preferences: BTreeMap<String, SeatExperiencePrefs>,
}

impl WorldExperienceState {
    /// Schedules a world event (optionally carrying an off-screen NPC schedule movement).
    pub fn schedule_event(&mut self, event: StoryWorldEvent) {
        self.world_events.push(event);
    }

    /// Schedules an environmental condition transition for a scene.
    pub fn schedule_env_delta(&mut self, delta: StoryEnvDelta) {
        self.pending_env_deltas.push(delta);
    }

    /// Records a committed interaction turn for a player seat at the current logical tick.
    pub fn record_seat_turn(&mut self, seat_id: impl Into<String>) {
        let next_seq = self
            .seat_activity
            .iter()
            .map(|record| record.event_seq)
            .max()
            .unwrap_or(0)
            + 1;
        self.seat_activity.push(SeatActivityRecord {
            seat_id: seat_id.into(),
            tick: self.logical_ticks,
            event_seq: next_seq,
        });
    }

    /// Records an explicit voluntary spotlight decline for a seat at the current logical tick.
    pub fn record_spotlight_decline(&mut self, seat_id: impl Into<String>, opportunity_seq: u64) {
        self.seat_declines.push(SeatDeclineRecord {
            seat_id: seat_id.into(),
            opportunity_seq,
            declined_at_tick: self.logical_ticks,
        });
    }
}

/// One due world event selected by `df_world::select_due_events`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DueWorldEventCue {
    pub id: String,
    pub label: String,
    pub due_tick: u64,
}

/// One off-screen NPC movement staged by `df_world::stage_schedule_advancement`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NpcMovementCue {
    pub event_id: String,
    pub npc_id: String,
    pub from_place: Option<String>,
    pub to_place: String,
}

/// One scene environmental delta staged by `df_world::stage_environmental_delta`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvironmentalChangeCue {
    pub place: String,
    pub previous_condition: String,
    pub condition: String,
}

/// Macro pacing cue produced by `df_experience::pacing::recommend`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacingCue {
    pub suggestion: String,
    pub quiet: bool,
    pub reduced_motion: bool,
}

/// Voluntary spotlight cue produced by `df_experience::spotlight::recommend`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpotlightCue {
    pub recommended_seat: Option<String>,
    pub accepted_activity: Option<usize>,
    pub cooling_down: Vec<String>,
}

/// Concise, structured world + experience cue injected into Jev's story prompt context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldExperienceCue {
    pub logical_tick: u64,
    pub due_events: Vec<DueWorldEventCue>,
    pub remaining_due_events: usize,
    pub npc_movements: Vec<NpcMovementCue>,
    pub environmental_changes: Vec<EnvironmentalChangeCue>,
    pub pacing: PacingCue,
    pub spotlight: SpotlightCue,
}

impl WorldExperienceCue {
    /// Renders a compact JSON object suitable for Jev's story prompt context (`world_experience`).
    pub fn to_prompt_json(&self) -> Value {
        json!({
            "logical_tick": self.logical_tick,
            "due_events": self.due_events,
            "remaining_due_events": self.remaining_due_events,
            "npc_movements": self.npc_movements,
            "environmental_changes": self.environmental_changes,
            "pacing": self.pacing,
            "spotlight": self.spotlight,
        })
    }
}

/// Typed evaluation failures from the `df-world` / `df-experience` bridge.
#[derive(Debug, PartialEq, Eq)]
pub enum WorldExperienceError {
    BuildIdentity,
    Checkpoint(CheckpointError),
    DueSelection(DueSelectionError),
    ScheduleAdvancement(ScheduleAdvancementError),
    EnvironmentalDelta(EnvironmentalDeltaError),
    Pacing(PacingError),
    Spotlight(SpotlightError),
    ActivityWindow(WindowError),
    RefusalMemory(RefusalError),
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

fn record_id(domain: &str, key: &str) -> RecordId {
    RecordId::from_bytes(&deterministic_bytes(domain, key)).expect("nonzero deterministic id")
}

fn member_id(key: &str) -> MemberId {
    MemberId::from_bytes(&deterministic_bytes("member", key)).expect("nonzero deterministic id")
}

fn fact_id(domain: &str, key: &str) -> FactId {
    FactId::from_bytes(&deterministic_bytes(domain, key)).expect("nonzero deterministic id")
}

fn operation_id(domain: &str, key: &str) -> OperationId {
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

fn seat_prefs(state: &WorldExperienceState, seat_id: &str) -> SeatExperiencePrefs {
    state
        .seat_preferences
        .get(seat_id)
        .cloned()
        .unwrap_or_default()
}

/// Evaluates `df-world` (due events, NPC schedule advancement, environmental deltas) and
/// `df-experience` (activity window, refusal cooldown, voluntary spotlight, macro pacing)
/// against `story` at `story.world_experience.logical_ticks + advance_ticks` without mutating
/// `story`.
pub fn evaluate_world_experience(
    story: &Story,
    advance_ticks: u64,
) -> Result<WorldExperienceCue, WorldExperienceError> {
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
    let mut event_id_to_story: BTreeMap<RecordId, &StoryWorldEvent> = BTreeMap::new();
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

    // --- df-world: 1) select_due_events ---
    let due_limits = DueSelectionLimits {
        queue_events: MAX_WORLD_RECORDS,
        selected_events: MAX_WORLD_RECORDS,
        output_bytes: MAX_OUTPUT_BYTES,
    };
    let due_selection = select_due_events(
        &checkpoint,
        &pins,
        DueSelectionRequest {
            expected_basis: basis,
            target_time,
            paused: false,
            deadline_remaining: Duration::from_secs(DUE_SELECTION_DEADLINE_SECS),
            policy: &policy_ref,
        },
        due_limits,
    )
    .map_err(WorldExperienceError::DueSelection)?;

    let due_events: Vec<DueWorldEventCue> = due_selection
        .events
        .iter()
        .filter_map(|scheduled| {
            let story_event = event_id_to_story.get(&scheduled.id)?;
            Some(DueWorldEventCue {
                id: story_event.id.clone(),
                label: story_event.label.clone(),
                due_tick: scheduled.due.ticks,
            })
        })
        .collect();
    let remaining_due_events = due_selection.remaining_due();

    // --- df-world: 2) stage_schedule_advancement ---
    let admitted_destinations: Vec<AdmittedScheduleDestination<'_>> = schedule_dest_storage
        .iter()
        .map(
            |(ev_id, def, ent, expected_loc, dest)| AdmittedScheduleDestination {
                event: *ev_id,
                definition: def,
                entity: *ent,
                expected_location: *expected_loc,
                destination: *dest,
            },
        )
        .collect();
    let advancement = stage_schedule_advancement(
        &checkpoint,
        &pins,
        Some(DueSelectionRequest {
            expected_basis: basis,
            target_time,
            paused: false,
            deadline_remaining: Duration::from_secs(DUE_SELECTION_DEADLINE_SECS),
            policy: &policy_ref,
        }),
        &admitted_destinations,
        ScheduleAdvancementLimits {
            selection: due_limits,
            entities: MAX_WORLD_RECORDS,
            destinations: MAX_WORLD_RECORDS,
            movements: MAX_WORLD_RECORDS,
            output_bytes: MAX_OUTPUT_BYTES,
        },
    )
    .map_err(WorldExperienceError::ScheduleAdvancement)?;

    let npc_movements: Vec<NpcMovementCue> = advancement
        .movements
        .iter()
        .filter_map(|mv| {
            let event_id = event_id_to_story.get(&mv.event)?.id.clone();
            let npc_id = npc_id_to_name.get(&mv.entity)?.clone();
            let from_place = mv
                .before
                .and_then(|loc| place_id_to_name.get(&loc).cloned());
            let to_place = place_id_to_name.get(&mv.after)?.clone();
            Some(NpcMovementCue {
                event_id,
                npc_id,
                from_place,
                to_place,
            })
        })
        .collect();

    // --- df-world: 3) stage_environmental_delta ---
    let admitted_env: Vec<AdmittedEnvironmentalChange<'_>> = env_delta_storage
        .iter()
        .map(
            |(expected, replacement, geometry, _, _, _)| AdmittedEnvironmentalChange {
                expected,
                replacement,
                geometry,
            },
        )
        .collect();
    let env_delta = stage_environmental_delta(
        &checkpoint,
        &pins,
        basis,
        Some(&admitted_env),
        EnvironmentalDeltaLimits {
            input_records: MAX_WORLD_RECORDS,
            changes: MAX_WORLD_RECORDS,
            output_bytes: MAX_OUTPUT_BYTES,
        },
    )
    .map_err(WorldExperienceError::EnvironmentalDelta)?;

    let environmental_changes: Vec<EnvironmentalChangeCue> = env_delta
        .replacements
        .iter()
        .filter_map(|replacement| {
            env_delta_storage
                .iter()
                .find(|(_, cand, _, _, _, _)| cand.location == replacement.location)
                .map(
                    |(_, _, _, place, previous_condition, condition)| EnvironmentalChangeCue {
                        place: place.clone(),
                        previous_condition: previous_condition.clone(),
                        condition: condition.clone(),
                    },
                )
        })
        .collect();

    // --- df-experience: 4) window + cooldown + spotlight ---
    let now_duration = Duration::from_secs(target_tick);
    let mut activity_window = ExperienceActivityWindow::<MemberId, u64>::new(
        session,
        run,
        ActivityWindowLimits {
            max_events: MAX_WORLD_RECORDS,
            horizon: Duration::from_secs(SPOTLIGHT_HORIZON_SECS),
        },
    )
    .map_err(WorldExperienceError::ActivityWindow)?;

    let mut ordered_activity = wx.seat_activity.clone();
    ordered_activity.sort_by_key(|record| (record.tick, record.event_seq));
    let cutoff = now_duration.checked_sub(Duration::from_secs(SPOTLIGHT_HORIZON_SECS));
    for record in &ordered_activity {
        let at = Duration::from_secs(record.tick);
        if at > now_duration || cutoff.is_some_and(|cut| at <= cut) {
            continue;
        }
        let op = operation_id(
            "seat-turn",
            &format!("{}:{}", record.seat_id, record.event_seq),
        );
        activity_window
            .observe(
                AcceptedActivity {
                    session,
                    run,
                    operation: op,
                    revision,
                    participant: member_id(&record.seat_id),
                    event: record.event_seq,
                    at,
                },
                revision,
                at,
            )
            .map_err(WorldExperienceError::ActivityWindow)?;
    }
    activity_window
        .advance(now_duration)
        .map_err(WorldExperienceError::ActivityWindow)?;

    let refusal_scope = RefusalScope { session, run };
    let mut refusal_memory = RefusalMemory::<MemberId, RecordId>::new(
        refusal_scope,
        MAX_WORLD_RECORDS,
        Duration::from_secs(SPOTLIGHT_DECLINE_COOLDOWN_SECS),
    )
    .map_err(WorldExperienceError::RefusalMemory)?;

    let mut ordered_declines = wx.seat_declines.clone();
    ordered_declines.sort_by_key(|record| (record.declined_at_tick, record.opportunity_seq));
    for decline in &ordered_declines {
        let at = Duration::from_secs(decline.declined_at_tick);
        if at > now_duration {
            continue;
        }
        let opp_id = record_id(
            "spotlight-decline",
            &format!("{}:{}", decline.seat_id, decline.opportunity_seq),
        );
        refusal_memory
            .record_decline(refusal_scope, member_id(&decline.seat_id), opp_id, at)
            .map_err(WorldExperienceError::RefusalMemory)?;
    }

    let mut member_to_seat: BTreeMap<MemberId, String> = BTreeMap::new();
    let mut participants: Vec<SpotlightParticipant> = Vec::with_capacity(seats.len());
    let mut hooks: Vec<(String, RecordId, CharacterHook)> = Vec::with_capacity(seats.len());
    for seat in &seats {
        let m_id = member_id(seat);
        member_to_seat.insert(m_id, seat.clone());
        let prefs = seat_prefs(wx, seat);
        participants.push(SpotlightParticipant {
            member: m_id,
            opted_in: prefs.opted_in,
            consent_generation: prefs.consent_generation.max(1),
            presence: if prefs.away {
                PresenceKind::VoluntaryAfk
            } else {
                PresenceKind::Connected
            },
        });
        let opp_id = record_id("spotlight-opp", seat);
        let hook = CharacterHook {
            id: record_id("spotlight-hook", seat),
            member: m_id,
            definition: hook_def.clone(),
            source_facts: vec![seed_fact_id],
            consent_generation: prefs.consent_generation.max(1),
            audience: AudienceScope::Shared,
        };
        hooks.push((seat.clone(), opp_id, hook));
    }

    let candidates: Vec<SpotlightCandidate<'_>> = hooks
        .iter()
        .map(|(_, opp_id, hook)| SpotlightCandidate {
            id: *opp_id,
            hook,
            basis,
            policy: &spotlight_policy_ref,
            expires: now_duration + Duration::from_secs(SPOTLIGHT_TTL_SECS),
            relevant: true,
        })
        .collect();

    let spotlight_outcome = spotlight::recommend(SpotlightRequest {
        basis,
        now: now_duration,
        policy: &spotlight_policy_ref,
        participants: &participants,
        candidates: &candidates,
        activity: &activity_window,
        refusals: &refusal_memory,
        limits: SpotlightLimits {
            max_participants: 64,
            max_candidates: 64,
            max_recommendations: 1,
        },
    })
    .map_err(WorldExperienceError::Spotlight)?;

    let (recommended_seat, accepted_activity) = match spotlight_outcome.recommendations.first() {
        Some(rec) => (
            member_to_seat.get(&rec.member).cloned(),
            Some(rec.accepted_activity),
        ),
        None => (None, None),
    };
    let cooling_down: Vec<String> = spotlight_outcome
        .decisions
        .iter()
        .filter(|decision| decision.reason == SpotlightReason::CoolingDown)
        .filter_map(|decision| {
            hooks
                .iter()
                .find(|(_, opp_id, _)| *opp_id == decision.opportunity)
                .map(|(seat, _, _)| seat.clone())
        })
        .collect();

    // --- df-experience: 5) pacing::recommend ---
    let primary_prefs = seat_prefs(wx, &primary_seat);
    let pacing_policy = PacingPolicy {
        definition: pacing_policy_ref.clone(),
        rest_after: Duration::from_secs(PACING_REST_AFTER_SECS),
        lower_intensity_at: PACING_LOWER_INTENSITY_AT,
        lower_after_fatigue: PACING_LOWER_AFTER_FATIGUE,
    };
    let pacing_outcome = pacing::recommend(
        Some(&checkpoint),
        &pins,
        PacingRequest {
            expected_basis: basis,
            member: member_id(&primary_seat),
            expected_policy: &pacing_policy_ref,
            observed_logical_time: current_time,
            observed_presentation_ticks: wx.presentation_ticks,
            paused: false,
        },
        Some(&pacing_policy),
        Some(PacingPreferences {
            basis,
            member: member_id(&primary_seat),
            allow_suggestions: primary_prefs.allow_pacing,
            reduced_motion: primary_prefs.reduced_motion,
            quiet: primary_prefs.quiet,
        }),
        PacingLimits {
            maximum_checkpoint_bytes: MAX_OUTPUT_BYTES,
            maximum_activity_windows: 64,
            maximum_observed_facts: 64,
            maximum_fatigue_entries: 64,
        },
    )
    .map_err(WorldExperienceError::Pacing)?;

    let pacing_cue = match pacing_outcome {
        PacingOutcome::Recommendation(rec) => PacingCue {
            suggestion: match rec.suggestion {
                PacingSuggestion::Continue => "continue".to_owned(),
                PacingSuggestion::LowerIntensity => "lower_intensity".to_owned(),
                PacingSuggestion::Rest => "rest".to_owned(),
            },
            quiet: rec.quiet,
            reduced_motion: rec.reduced_motion,
        },
        PacingOutcome::NoIntervention { reason, .. } => PacingCue {
            suggestion: match reason {
                NoInterventionReason::Declined => "declined".to_owned(),
                NoInterventionReason::NoActivity => "no_activity".to_owned(),
                NoInterventionReason::Paused => "paused".to_owned(),
                NoInterventionReason::Replay => "replay".to_owned(),
            },
            quiet: primary_prefs.quiet,
            reduced_motion: primary_prefs.reduced_motion,
        },
    };

    Ok(WorldExperienceCue {
        logical_tick: target_tick,
        due_events,
        remaining_due_events,
        npc_movements,
        environmental_changes,
        pacing: pacing_cue,
        spotlight: SpotlightCue {
            recommended_seat,
            accepted_activity,
            cooling_down,
        },
    })
}

/// Evaluates and commits one story-turn advance onto `story.world_experience`, applying all
/// staged due events, NPC schedule movements, and environmental deltas.
pub fn advance_world_experience(
    story: &mut Story,
    advance_ticks: u64,
) -> Result<WorldExperienceCue, WorldExperienceError> {
    let cue = evaluate_world_experience(story, advance_ticks)?;
    let wx = &mut story.world_experience;
    wx.logical_ticks = cue.logical_tick;
    wx.revision_sequence = wx.revision_sequence.saturating_add(1).max(1);
    wx.presentation_ticks = wx.presentation_ticks.saturating_add(1);
    if advance_ticks > 0 {
        wx.fatigue_beats = wx.fatigue_beats.saturating_add(1);
    }
    for fired in &cue.due_events {
        if let Some(event) = wx.world_events.iter_mut().find(|ev| ev.id == fired.id) {
            event.fired = true;
        }
    }
    for movement in &cue.npc_movements {
        wx.npc_locations
            .insert(movement.npc_id.clone(), movement.to_place.clone());
    }
    for change in &cue.environmental_changes {
        wx.environments
            .insert(change.place.clone(), change.condition.clone());
        for delta in wx.pending_env_deltas.iter_mut() {
            if delta.place == change.place
                && delta.condition == change.condition
                && delta.due_tick <= cue.logical_tick
            {
                delta.applied = true;
            }
        }
    }
    df_observe::record_audit_line(
        "WORLD_EXPERIENCE",
        format!(
            "WORLD_EXPERIENCE tick_advanced tick={} advance_ticks={} due_events={} \
             npc_movements={} env_changes={} pacing={}",
            cue.logical_tick,
            advance_ticks,
            cue.due_events.len(),
            cue.npc_movements.len(),
            cue.environmental_changes.len(),
            cue.pacing.suggestion,
        ),
    );
    Ok(cue)
}

/// Evaluates the current `story` state without mutating it and returns the prompt-ready JSON cue
/// for Jev's story context.
pub(crate) fn prompt_cue_json(story: &Story) -> Value {
    match evaluate_world_experience(story, 0) {
        Ok(cue) => cue.to_prompt_json(),
        Err(_) => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use df_content::persona::backfill::NarrativeGuidance;
    use df_narrative::{PlotSteeringState, StoryGenre};

    use super::*;
    use crate::persona::story::{StoryBeat, StoryCharacter, StoryScene};
    use crate::persona::story_clues::Findings;
    use crate::persona::story_present::Company;

    fn sample_story() -> Story {
        let guidance = NarrativeGuidance::default();
        Story {
            genre: StoryGenre::Mystery,
            title: "Lanterns of the Grey Quay".to_owned(),
            hook: "A harbour bell rings twice at dusk with no hand on the rope.".to_owned(),
            truth: "The customs clerk hid the smuggled ledger under the lighthouse pier."
                .to_owned(),
            culprit: "customs_clerk".to_owned(),
            motive: "To cover his debt before the magistrate arrives.".to_owned(),
            closing_questions: vec!["Who rang the harbour bell?".to_owned()],
            scenes: vec![
                StoryScene {
                    id: "harbour_quay".to_owned(),
                    place: "The fog-bound harbour quay.".to_owned(),
                    dressing: vec!["wet cobblestones".to_owned()],
                    danger: "A rising squall threatens the moorings.".to_owned(),
                    music: "Low strings and distant harbour bells.".to_owned(),
                },
                StoryScene {
                    id: "lighthouse_pier".to_owned(),
                    place: "The stone pier beneath the old lighthouse.".to_owned(),
                    dressing: vec!["salt-crusted pilings".to_owned()],
                    danger: "The tide surges over the lower steps.".to_owned(),
                    music: "Steady drums and wind.".to_owned(),
                },
            ],
            characters: vec![
                StoryCharacter {
                    id: "hero_aria".to_owned(),
                    name: "Aria".to_owned(),
                    new: false,
                    part: "player".to_owned(),
                    role: "wandering bard".to_owned(),
                    look: "A keen-eyed traveller in a green cloak.".to_owned(),
                    guidance: guidance.clone(),
                    backstory: Default::default(),
                    secrets: Vec::new(),
                },
                StoryCharacter {
                    id: "hero_bram".to_owned(),
                    name: "Bram".to_owned(),
                    new: false,
                    part: "player".to_owned(),
                    role: "veteran ranger".to_owned(),
                    look: "A broad-shouldered archer in oiled leather.".to_owned(),
                    guidance: guidance.clone(),
                    backstory: Default::default(),
                    secrets: Vec::new(),
                },
                StoryCharacter {
                    id: "customs_clerk".to_owned(),
                    name: "Edric".to_owned(),
                    new: false,
                    part: "schemer".to_owned(),
                    role: "harbour customs clerk".to_owned(),
                    look: "A stooped clerk with ink-stained cuffs.".to_owned(),
                    guidance,
                    backstory: Default::default(),
                    secrets: Vec::new(),
                },
            ],
            bonds: Vec::new(),
            evidence: Vec::new(),
            beats: vec![StoryBeat {
                id: "quay_arrival".to_owned(),
                scene: "harbour_quay".to_owned(),
                happens: "The party hears the harbour bell.".to_owned(),
                turns_on: "Spotting who slipped away toward the pier.".to_owned(),
                leads: String::new(),
                moves: Vec::new(),
                exhibits: Vec::new(),
            }],
            encounters: Vec::new(),
            surprises: Vec::new(),
            ways: Vec::new(),
            items: Vec::new(),
            narration: Vec::new(),
            struck: Vec::new(),
            served: Vec::new(),
            revealable: None,
            findings: Findings::default(),
            phase: None,
            company: Company::default(),
            steering: PlotSteeringState::default(),
            world_experience: WorldExperienceState::default(),
        }
    }

    #[test]
    fn due_events_npc_schedule_advancement_and_environmental_delta_stage_as_time_advances() {
        let mut story = sample_story();
        story
            .world_experience
            .npc_locations
            .insert("customs_clerk".to_owned(), "harbour_quay".to_owned());
        story
            .world_experience
            .environments
            .insert("harbour_quay".to_owned(), "misty".to_owned());
        story.world_experience.schedule_event(StoryWorldEvent {
            id: "clerk_slips_to_pier".to_owned(),
            label: "The customs clerk slips away toward the lighthouse pier.".to_owned(),
            due_tick: 60,
            npc_id: Some("customs_clerk".to_owned()),
            from_place: Some("harbour_quay".to_owned()),
            to_place: Some("lighthouse_pier".to_owned()),
            fired: false,
        });
        story.world_experience.schedule_event(StoryWorldEvent {
            id: "midnight_bell".to_owned(),
            label: "The midnight watch bell tolls.".to_owned(),
            due_tick: 300,
            npc_id: None,
            from_place: None,
            to_place: None,
            fired: false,
        });
        story.world_experience.schedule_env_delta(StoryEnvDelta {
            place: "harbour_quay".to_owned(),
            condition: "squall_rising".to_owned(),
            due_tick: 60,
            applied: false,
        });

        // At tick 30 nothing is due yet.
        let early = advance_world_experience(&mut story, 30).expect("early advance succeeds");
        assert_eq!(early.logical_tick, 30);
        assert!(early.due_events.is_empty());
        assert!(early.npc_movements.is_empty());
        assert!(early.environmental_changes.is_empty());
        assert_eq!(
            story
                .world_experience
                .npc_locations
                .get("customs_clerk")
                .map(String::as_str),
            Some("harbour_quay")
        );

        // Advancing another 30 ticks reaches tick 60: event, NPC move, and env delta all fire.
        let at_60 = advance_world_experience(&mut story, 30).expect("tick 60 advance succeeds");
        assert_eq!(at_60.logical_tick, 60);
        assert_eq!(at_60.due_events.len(), 1);
        assert_eq!(at_60.due_events[0].id, "clerk_slips_to_pier");
        assert_eq!(at_60.npc_movements.len(), 1);
        assert_eq!(at_60.npc_movements[0].npc_id, "customs_clerk");
        assert_eq!(
            at_60.npc_movements[0].from_place.as_deref(),
            Some("harbour_quay")
        );
        assert_eq!(at_60.npc_movements[0].to_place, "lighthouse_pier");
        assert_eq!(at_60.environmental_changes.len(), 1);
        assert_eq!(at_60.environmental_changes[0].place, "harbour_quay");
        assert_eq!(at_60.environmental_changes[0].previous_condition, "misty");
        assert_eq!(at_60.environmental_changes[0].condition, "squall_rising");

        // Committed state reflects the NPC move and environmental transition, and future event
        // stays pending.
        assert_eq!(
            story
                .world_experience
                .npc_locations
                .get("customs_clerk")
                .map(String::as_str),
            Some("lighthouse_pier")
        );
        assert_eq!(
            story
                .world_experience
                .environments
                .get("harbour_quay")
                .map(String::as_str),
            Some("squall_rising")
        );
        assert!(story.world_experience.world_events[0].fired);
        assert!(!story.world_experience.world_events[1].fired);
        assert!(story.world_experience.pending_env_deltas[0].applied);
    }

    #[test]
    fn spotlight_recommends_quieter_player_and_respects_decline_cooldown_and_pacing() {
        let mut story = sample_story();
        // Aria has spoken twice; Bram has not spoken yet.
        story.world_experience.record_seat_turn("hero_aria");
        story.world_experience.logical_ticks = 20;
        story.world_experience.record_seat_turn("hero_aria");

        let cue = evaluate_world_experience(&story, 10).expect("evaluate spotlight");
        assert_eq!(cue.spotlight.recommended_seat.as_deref(), Some("hero_bram"));
        assert_eq!(cue.spotlight.accepted_activity, Some(0));
        assert!(cue.spotlight.cooling_down.is_empty());
        assert_eq!(cue.pacing.suggestion, "continue");

        // Bram explicitly declines spotlight at tick 20 -> enters cooldown; Aria gets recommended.
        story
            .world_experience
            .record_spotlight_decline("hero_bram", 1);
        let during_cooldown = evaluate_world_experience(&story, 60).expect("evaluate cooldown");
        assert_eq!(
            during_cooldown.spotlight.recommended_seat.as_deref(),
            Some("hero_aria")
        );
        assert_eq!(during_cooldown.spotlight.accepted_activity, Some(2));
        assert_eq!(during_cooldown.spotlight.cooling_down, vec!["hero_bram"]);

        // After the 300s cooldown expires, Bram is eligible again.
        let after_cooldown = evaluate_world_experience(&story, 300).expect("after cooldown");
        assert_eq!(
            after_cooldown.spotlight.recommended_seat.as_deref(),
            Some("hero_bram")
        );
        assert!(after_cooldown.spotlight.cooling_down.is_empty());

        // High tension triggers macro pacing LowerIntensity.
        story.steering.bump_tension(PACING_LOWER_INTENSITY_AT as u8);
        let high_tension = evaluate_world_experience(&story, 0).expect("high tension pacing");
        assert_eq!(high_tension.pacing.suggestion, "lower_intensity");

        // Long active session triggers macro pacing Rest.
        story.world_experience.logical_ticks = PACING_REST_AFTER_SECS;
        let long_session = evaluate_world_experience(&story, 0).expect("rest pacing");
        assert_eq!(long_session.pacing.suggestion, "rest");
    }

    #[test]
    fn prompt_cue_json_includes_live_world_and_experience_fields() {
        let mut story = sample_story();
        story.world_experience.record_seat_turn("hero_aria");
        story.world_experience.schedule_event(StoryWorldEvent {
            id: "harbour_fog_bell".to_owned(),
            label: "The harbour fog bell rings.".to_owned(),
            due_tick: 0,
            npc_id: None,
            from_place: None,
            to_place: None,
            fired: false,
        });

        let rendered = prompt_cue_json(&story);
        assert_eq!(rendered["logical_tick"], json!(0));
        assert_eq!(rendered["due_events"][0]["id"], json!("harbour_fog_bell"));
        assert_eq!(
            rendered["spotlight"]["recommended_seat"],
            json!("hero_bram")
        );
        assert_eq!(rendered["pacing"]["suggestion"], json!("continue"));
    }
}
