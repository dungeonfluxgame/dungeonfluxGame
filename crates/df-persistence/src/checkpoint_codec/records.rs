use df_model::checkpoint::*;

use super::wire::{CodecError, Decoder, Encoder, Wire, enum_wire, record_wire};

// Explicit schema-2 mapping; schema 1 cannot supply social or agreement provenance.
record_wire!(AcceptedChoice {
    participant,
    offer,
    selected,
    source
});
record_wire!(AcceptedDecision {
    operation,
    revision,
    facts,
    draws,
    effects,
    source_policy,
    semantic_output
});
record_wire!(ActiveEffect {
    id,
    source,
    origin,
    source_entity,
    targets,
    starts,
    expires,
    concentration_owner,
    choices
});
record_wire!(ActivityWindow {
    member,
    started,
    ends,
    observed_facts,
    spotlight_opt_in
});
record_wire!(ActualDraw {
    operation,
    ordinal,
    resolution,
    window,
    sides,
    value,
    source
});
record_wire!(AssetDemand {
    id,
    basis,
    key,
    priority,
    mode,
    expires,
    budget_reservation,
    maximum_bytes,
    policy
});
record_wire!(AssetDependency {
    asset,
    prerequisites
});
record_wire!(AssetJobState {
    job,
    demand,
    generation,
    state,
    published,
    dispatch
});
enum_wire!(AssetKind {
    1 => Image,
    2 => Audio,
    3 => Video,
    4 => TacticalGeometry,
});
enum_wire!(AssetLifecycle {
    1 => Missing,
    2 => Queued,
    3 => Generating,
    4 => Ready,
    5 => Failed,
    6 => Cancelled,
    7 => Stale,
    8 => Superseded,
});
record_wire!(AssetReference {
    key,
    digest,
    byte_length,
    kind
});
record_wire!(AssetRequestKey {
    schema,
    source,
    moment,
    identity,
    style,
    voice,
    provider,
    model,
    format,
    references,
    audience,
    parameters
});
record_wire!(AttributedClaim {
    id,
    holder,
    subject,
    claim,
    evidence,
    audience,
    source
});
impl Wire for AudienceScope {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        match self {
            Self::Shared => 1_u16.write(output),
            Self::Members(value) => {
                2_u16.write(output)?;
                value.write(output)
            }
            Self::Host => 3_u16.write(output),
        }
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        match u16::read(input)? {
            1 => Ok(Self::Shared),
            2 => Ok(Self::Members(Wire::read(input)?)),
            3 => Ok(Self::Host),
            _ => Err(CodecError::InvalidValue),
        }
    }
}
impl Wire for AudioDestination {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        match self {
            Self::PublicRoom(value) => {
                1_u16.write(output)?;
                value.write(output)
            }
            Self::PrivateListener { member, binding } => {
                2_u16.write(output)?;
                member.write(output)?;
                binding.write(output)?;
                Ok(())
            }
        }
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        match u16::read(input)? {
            1 => Ok(Self::PublicRoom(Wire::read(input)?)),
            2 => Ok(Self::PrivateListener {
                member: Wire::read(input)?,
                binding: Wire::read(input)?,
            }),
            _ => Err(CodecError::InvalidValue),
        }
    }
}
record_wire!(AudioOutputLease {
    id,
    destination,
    generation,
    audience,
    device_unlocked
});
record_wire!(AudioTopology {
    policy,
    outputs,
    captures
});
record_wire!(Basis {
    session,
    run,
    revision
});
enum_wire!(BookendKind {
    1 => Recap,
    2 => SpeculativeTrailer,
});
record_wire!(BookendPlan {
    spec,
    selection,
    shots,
    captions,
    fallback
});
record_wire!(BookendSpec {
    id,
    basis,
    kind,
    from,
    through,
    audience,
    locale,
    policy,
    maximum_shots,
    maximum_duration_ticks,
    maximum_text_bytes,
    maximum_asset_bytes,
    expires,
    mode,
    budget_reservation
});
record_wire!(CanonicalPack {
    revision,
    digest,
    bible,
    identities
});
record_wire!(CaptureLease {
    id,
    member,
    binding,
    generation,
    permitted_offer,
    format
});
record_wire!(CatchUpCursor {
    last_processed,
    pending_events,
    policy,
    time
});
record_wire!(CharacterDraft {
    entity,
    member,
    ancestry,
    background,
    classes,
    choices,
    phase
});
record_wire!(CharacterHook {
    id,
    member,
    definition,
    source_facts,
    consent_generation,
    audience
});
record_wire!(CharacterState {
    entity,
    build,
    owner,
    choices
});
record_wire!(CheckpointPins {
    rules,
    content,
    build
});
record_wire!(ConsolidationCandidate {
    id,
    job,
    basis,
    episodes,
    summaries,
    source_digest,
    source_revision,
    access_generation,
    index_generation
});
record_wire!(ContentAdmission {
    candidate,
    result,
    definition,
    definition_digest,
    source,
    handler,
    ruleset,
    approval,
    disclosed_to,
    operation
});
record_wire!(ContentCandidate {
    id,
    basis,
    generator,
    model,
    policy,
    template,
    source,
    origin,
    audience,
    bounded_parameters
});
record_wire!(ContentPins {
    content,
    content_digest,
    package,
    package_digest
});
record_wire!(ContentReference { package, entry });
enum_wire!(ContentValidation {
    1 => StandardCompatible,
    2 => NeedsCustomApproval,
    3 => UnsupportedMechanic,
    4 => SourceGap,
    5 => Rejected,
});
record_wire!(ContextualPrivateOffer {
    id,
    member,
    resolution,
    window,
    facts,
    policy,
    access_generation
});
record_wire!(ContinuityState {
    creation,
    simulation,
    catch_up,
    environment,
    travel,
    witnesses,
    rumors,
    journal,
    summaries,
    retrieval,
    retrieved,
    consolidation,
    npcs,
    hooks,
    arcs,
    remote,
    presence,
    audio,
    private_offers,
    knowledge_cues,
    moments,
    demands,
    asset_jobs,
    asset_dependencies,
    canonical_packs,
    shots,
    prefetch,
    scenes,
    item_origins,
    bookends,
    exports,
    critical_cues,
    content_candidates,
    content_admissions,
    recovery
});
record_wire!(ConversationState {
    id,
    participants,
    topic,
    accepted_facts
});
enum_wire!(CreationPhase {
    1 => Selecting,
    2 => AwaitingValidation,
    3 => Accepted,
});
record_wire!(CriticalCueEligibility {
    id,
    fact,
    resolution,
    audience,
    ready_assets,
    policy,
    maximum_duration_ticks
});
enum_wire!(DemandPriority {
    1 => InteractionCritical,
    2 => SoonLikely,
    3 => Optional,
});
record_wire!(DurableIntent {
    id,
    basis,
    operation,
    slot,
    kind,
    job,
    timer,
    generation,
    status,
    definition
});
enum_wire!(DurableStatus {
    1 => Pending,
    2 => Claimed,
    3 => SentUnknown,
    4 => Completed,
    5 => Failed,
    6 => Cancelled,
});
enum_wire!(EffectKind {
    1 => RunAi,
    2 => RunMedia,
    3 => LoadMemoryCandidates,
    4 => ArmTimer,
    5 => CancelJob,
    6 => CancelTimer,
    7 => PublishPresentation,
});

// Legacy fields remain byte-identical. Version 4 carries the complete optional tactical
// snapshots once at the checkpoint boundary, after the legacy state document.
impl Wire for EncounterState {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        self.id.write(output)?;
        self.definition.write(output)?;
        self.participants.write(output)?;
        self.turn_order.write(output)?;
        self.active_turn.write(output)?;
        self.objectives.write(output)?;
        self.combat_policy.write(output)
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        Ok(Self {
            id: RecordId::read(input)?,
            definition: ContentReference::read(input)?,
            participants: Vec::read(input)?,
            turn_order: Vec::read(input)?,
            active_turn: Option::read(input)?,
            objectives: Vec::read(input)?,
            combat_policy: ContentReference::read(input)?,
            tactical: None,
        })
    }
}

// Opaque byte payloads consume the byte/allocation budget, not the record-item budget.
fn write_tactical_bytes(bytes: &[u8], output: &mut Encoder) -> Result<(), CodecError> {
    if bytes.len() > 1024 * 1024 {
        return Err(CodecError::Capacity);
    }
    output.allocate(bytes.len())?;
    u32::try_from(bytes.len())
        .map_err(|_| CodecError::Capacity)?
        .write(output)?;
    output.put(bytes)
}

fn read_tactical_bytes(input: &mut Decoder<'_>) -> Result<Vec<u8>, CodecError> {
    let count = usize::try_from(u32::read(input)?).map_err(|_| CodecError::Capacity)?;
    if count > 1024 * 1024 {
        return Err(CodecError::Capacity);
    }
    input.allocate(count)?;
    let bytes = input.take(count)?;
    let mut owned = Vec::new();
    owned
        .try_reserve_exact(count)
        .map_err(|_| CodecError::Capacity)?;
    input.allocate(
        owned
            .capacity()
            .checked_sub(count)
            .ok_or(CodecError::Capacity)?,
    )?;
    owned.extend_from_slice(bytes);
    Ok(owned)
}

impl Wire for TacticalSnapshot {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        self.schema.write(output)?;
        self.source_revision.write(output)?;
        self.scene_digest.write(output)?;
        write_tactical_bytes(&self.scene, output)?;
        self.layout.write(output)?;
        self.actors.write(output)?;
        write_tactical_bytes(&self.state, output)
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        Ok(Self {
            schema: Wire::read(input)?,
            source_revision: Wire::read(input)?,
            scene_digest: Wire::read(input)?,
            scene: read_tactical_bytes(input)?,
            layout: Wire::read(input)?,
            actors: Wire::read(input)?,
            state: read_tactical_bytes(input)?,
        })
    }
}

record_wire!(CharacterAppearance {
    features,
    outfit,
    outfit_revision
});
record_wire!(EntityIdentityRevision {
    entity,
    revision,
    character_appearance,
    source_facts,
    appearances,
    voice,
    sound
});
record_wire!(EntitySimulation {
    entity,
    tier,
    policy,
    last_advanced
});
record_wire!(EnvironmentalState {
    location,
    definition,
    change_facts
});
enum_wire!(ExecutionMode {
    1 => Live,
    2 => PreparedOnly,
    3 => Replay,
});
record_wire!(ExportGrant {
    id,
    bookend,
    recipients,
    selection,
    assets,
    rights,
    source_revision,
    access_generation,
    suppression_generation,
    expires,
    revoked,
    downloaded_copy_retraction_supported
});
record_wire!(FactSelection {
    facts,
    attributed_claims,
    audience
});
impl Wire for FactValue {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        match self {
            Self::EntityCreated { entity, definition } => {
                1_u16.write(output)?;
                entity.write(output)?;
                definition.write(output)?;
                Ok(())
            }
            Self::EntityMoved {
                entity,
                destination,
                position,
            } => {
                2_u16.write(output)?;
                entity.write(output)?;
                destination.write(output)?;
                position.write(output)?;
                Ok(())
            }
            Self::ResourceChanged {
                entity,
                resource,
                before,
                after,
                source,
            } => {
                3_u16.write(output)?;
                entity.write(output)?;
                resource.write(output)?;
                before.write(output)?;
                after.write(output)?;
                source.write(output)?;
                Ok(())
            }
            Self::DrawAccepted { operation, ordinal } => {
                4_u16.write(output)?;
                operation.write(output)?;
                ordinal.write(output)?;
                Ok(())
            }
            Self::ChoiceAccepted {
                resolution,
                window,
                choice,
            } => {
                5_u16.write(output)?;
                resolution.write(output)?;
                window.write(output)?;
                choice.write(output)?;
                Ok(())
            }
            Self::RulingAccepted {
                resolution,
                window,
                ruling,
            } => {
                6_u16.write(output)?;
                resolution.write(output)?;
                window.write(output)?;
                ruling.write(output)?;
                Ok(())
            }
            Self::TimeAdvanced { before, after } => {
                7_u16.write(output)?;
                before.write(output)?;
                after.write(output)?;
                Ok(())
            }
            Self::ContentEvent {
                definition,
                subjects,
            } => {
                8_u16.write(output)?;
                definition.write(output)?;
                subjects.write(output)?;
                Ok(())
            }
        }
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        match u16::read(input)? {
            1 => Ok(Self::EntityCreated {
                entity: Wire::read(input)?,
                definition: Wire::read(input)?,
            }),
            2 => Ok(Self::EntityMoved {
                entity: Wire::read(input)?,
                destination: Wire::read(input)?,
                position: Wire::read(input)?,
            }),
            3 => Ok(Self::ResourceChanged {
                entity: Wire::read(input)?,
                resource: Wire::read(input)?,
                before: Wire::read(input)?,
                after: Wire::read(input)?,
                source: Wire::read(input)?,
            }),
            4 => Ok(Self::DrawAccepted {
                operation: Wire::read(input)?,
                ordinal: Wire::read(input)?,
            }),
            5 => Ok(Self::ChoiceAccepted {
                resolution: Wire::read(input)?,
                window: Wire::read(input)?,
                choice: Wire::read(input)?,
            }),
            6 => Ok(Self::RulingAccepted {
                resolution: Wire::read(input)?,
                window: Wire::read(input)?,
                ruling: Wire::read(input)?,
            }),
            7 => Ok(Self::TimeAdvanced {
                before: Wire::read(input)?,
                after: Wire::read(input)?,
            }),
            8 => Ok(Self::ContentEvent {
                definition: Wire::read(input)?,
                subjects: Wire::read(input)?,
            }),
            _ => Err(CodecError::InvalidValue),
        }
    }
}
record_wire!(GameFact {
    id,
    revision,
    operation,
    ordinal,
    cause,
    audience,
    value
});
record_wire!(GameState {
    mode,
    logical_time,
    members,
    entities,
    characters,
    resources,
    inventory,
    facts,
    draws,
    decisions,
    pending,
    intents,
    timers,
    active_effects,
    knowledge,
    beliefs,
    memories,
    schedules,
    threats,
    relationships,
    conversations,
    obligations,
    narrative,
    encounters,
    activity,
    tempo,
    presentation,
    continuity
});
record_wire!(InventoryItem {
    item,
    owner,
    quantity,
    source,
    origin,
    attunement_owner
});
record_wire!(ItemOrigin {
    item,
    award_operation,
    source_fact,
    definition,
    identity_revision
});
record_wire!(JournalEntry {
    id,
    source_facts,
    attributed_claims,
    audience,
    text
});
record_wire!(KnowledgeCue {
    id,
    source_facts,
    audience,
    definition
});
record_wire!(KnowledgeGrant {
    observer,
    fact,
    source
});
record_wire!(LogicalTime {
    ticks,
    ticks_per_second
});
record_wire!(LostGameRange { from, through });
record_wire!(MembershipLink { member, character });
record_wire!(MemoryEpisode {
    id,
    holder,
    source_facts,
    retained_text,
    audience,
    source_revision
});
record_wire!(MemorySummary {
    id,
    episodes,
    derived_claims,
    source_digest,
    source_revision,
    summarizer,
    model,
    policy,
    audience,
    text,
    incomplete
});
record_wire!(NarrativeMoment {
    id,
    location,
    characters,
    facts,
    attributed_claims,
    audience,
    semantic_focus,
    identity_revision
});
record_wire!(NarrativeState {
    definition,
    active_beats,
    completed_beats,
    open_threads,
    accepted_facts,
    remaining_budget
});
record_wire!(NpcState {
    entity,
    role,
    personality,
    motivations,
    goals,
    needs,
    fears,
    known_facts,
    beliefs,
    secrets
});
impl Wire for RelationshipAxisProvenance {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        match self {
            Self::AuthoredBaseline { source } => {
                1_u16.write(output)?;
                source.write(output)
            }
            Self::AcceptedFact {
                source,
                fact,
                source_policy,
                witness,
            } => {
                2_u16.write(output)?;
                source.write(output)?;
                fact.write(output)?;
                source_policy.write(output)?;
                witness.write(output)
            }
        }
    }

    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        match u16::read(input)? {
            1 => Ok(Self::AuthoredBaseline {
                source: Wire::read(input)?,
            }),
            2 => Ok(Self::AcceptedFact {
                source: Wire::read(input)?,
                fact: Wire::read(input)?,
                source_policy: Wire::read(input)?,
                witness: Wire::read(input)?,
            }),
            _ => Err(CodecError::InvalidValue),
        }
    }
}
enum_wire!(ObligationStatus {
    1 => Active,
    2 => Fulfilled,
    3 => Broken,
    4 => Expired,
    5 => Cancelled,
});
enum_wire!(ObligationAction {
    1 => Fulfill,
    2 => Break,
    3 => Expire,
    4 => Cancel,
});
record_wire!(ObligationAgreement {
    source,
    fact,
    source_policy,
    at
});
record_wire!(ObligationTransition {
    action,
    source,
    fact,
    source_policy,
    at
});
record_wire!(Obligation {
    id,
    obligor,
    beneficiary,
    definition,
    terms,
    due,
    agreement,
    status,
    transition
});
record_wire!(OfferedResponse {
    participant,
    offer,
    options,
    source
});
record_wire!(OwnedTimer {
    id,
    basis,
    generation,
    due,
    source,
    status
});
record_wire!(ParticipantPresence {
    member,
    bindings,
    state,
    policy
});
impl Wire for PendingInput {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        match self {
            Self::Choice { remaining } => {
                1_u16.write(output)?;
                remaining.write(output)?;
                Ok(())
            }
            Self::Roll {
                participant,
                sides,
                source,
            } => {
                2_u16.write(output)?;
                participant.write(output)?;
                sides.write(output)?;
                source.write(output)?;
                Ok(())
            }
            Self::Reaction { remaining } => {
                3_u16.write(output)?;
                remaining.write(output)?;
                Ok(())
            }
            Self::Ruling { permitted, source } => {
                4_u16.write(output)?;
                permitted.write(output)?;
                source.write(output)?;
                Ok(())
            }
        }
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        match u16::read(input)? {
            1 => Ok(Self::Choice {
                remaining: Wire::read(input)?,
            }),
            2 => Ok(Self::Roll {
                participant: Wire::read(input)?,
                sides: Wire::read(input)?,
                source: Wire::read(input)?,
            }),
            3 => Ok(Self::Reaction {
                remaining: Wire::read(input)?,
            }),
            4 => Ok(Self::Ruling {
                permitted: Wire::read(input)?,
                source: Wire::read(input)?,
            }),
            _ => Err(CodecError::InvalidValue),
        }
    }
}
record_wire!(PendingResolution {
    id,
    basis,
    continuation,
    window,
    next,
    choices,
    draw_ordinals,
    spent,
    rulings
});
record_wire!(PerformanceHint {
    definition,
    voice,
    emphasis_facts
});
record_wire!(Position { x, y, z });
record_wire!(PrefetchPolicy {
    definition,
    maximum_candidates,
    maximum_branches,
    maximum_bytes,
    maximum_duration_ticks
});
enum_wire!(PresenceKind {
    1 => Connected,
    2 => Sleeping,
    3 => Disconnected,
    4 => VoluntaryAfk,
});
record_wire!(PresentationDemand {
    id,
    definition,
    audience,
    causal_facts,
    source_revision
});
record_wire!(RecoveryState {
    origin,
    retired_epochs,
    lost_ranges,
    suppression_generation,
    redacted_records,
    unavailable_sources
});
record_wire!(RelationshipAxisState { value, provenance });
record_wire!(Relationship {
    subject,
    object,
    policy,
    state,
    trust,
    affection,
    respect,
    fear,
    suspicion,
    debt,
    familiarity
});
record_wire!(RemotePlayPolicy {
    definition,
    maximum_participants,
    maximum_connections,
    maximum_capture_leases,
    device_matrix
});
record_wire!(ResolutionWindow {
    id,
    phase,
    causal_fact,
    source,
    timer
});
record_wire!(ResourceSpend {
    owner,
    resource,
    amount,
    source
});
record_wire!(ResourceState {
    owner,
    resource,
    value,
    minimum,
    maximum,
    source
});
enum_wire!(RestoreKind {
    1 => DebugFork,
    2 => Disaster,
});
record_wire!(RestoreOrigin {
    kind,
    checkpoint_digest,
    origin,
    process_generation
});
enum_wire!(RetrievalPurpose {
    1 => NpcContext,
    2 => PlayerRecall,
    3 => RecapHistory,
});
record_wire!(RetrievalRequest {
    id,
    basis,
    observer,
    purpose,
    topics,
    entities,
    from,
    through,
    maximum_items,
    maximum_bytes,
    maximum_tokens,
    access_generation,
    index_generation,
    source_digest,
    policy
});
record_wire!(RetrievedMemory {
    request,
    episodes,
    facts,
    attributed_claims,
    snippets,
    source_revision,
    index_generation,
    access_generation,
    incomplete
});
record_wire!(RuleReference {
    catalog,
    source,
    entry,
    clause
});
enum_wire!(RulesMode {
    1 => Standard2024,
    2 => DisclosedCustom,
});
record_wire!(RulesPins {
    mode,
    ruleset,
    catalog,
    catalog_digest,
    source_manifest,
    source_manifest_digest,
    handler,
    handler_digest
});
record_wire!(RumorTransmission {
    id,
    claim,
    sender,
    recipient,
    evidence,
    policy,
    remaining_hops,
    audience
});
record_wire!(SceneIdentityRevision {
    scene,
    revision,
    source_facts,
    geometry,
    canonical_pack
});
record_wire!(ScheduledEvent {
    id,
    entity,
    due,
    definition
});
record_wire!(ScopedRuling {
    adjudicator,
    selected,
    source,
    audience
});
record_wire!(SecretPolicy {
    holder,
    claims,
    policy,
    permitted_audience
});
record_wire!(ShotPlan {
    id,
    moment,
    subjects,
    audience,
    duration_ticks,
    definition,
    references,
    performance
});
enum_wire!(SimulationTier {
    1 => Active,
    2 => Scheduled,
    3 => Dormant,
});
record_wire!(StoryArc {
    id,
    definition,
    phase,
    source_facts,
    active_hooks
});
record_wire!(TempoState {
    policy,
    presentation_ticks,
    intensity,
    inertia,
    fatigue
});
record_wire!(ThreatClock {
    id,
    definition,
    progress,
    capacity
});
record_wire!(TravelLeg {
    id,
    travelers,
    from,
    destination,
    route,
    starts,
    arrives,
    source
});
enum_wire!(TriggerPhase {
    1 => BeforeDraw,
    2 => AfterDraw,
    3 => BeforeConsequence,
    4 => AfterConsequence,
});
record_wire!(VisualBible {
    revision,
    definition,
    palette,
    style,
    references
});
record_wire!(WitnessRecord {
    id,
    observer,
    fact,
    perceived_at,
    source
});
record_wire!(WorldEntity {
    id,
    definition,
    location,
    position,
    identity_revision
});
