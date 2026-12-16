use df_model::checkpoint::*;
use df_types::{
    BuildIdentity, BuildRevision, ClientBindingId, MemberId, OperationId, RecoveryEpoch,
    RevisionLabel, RunId, SessionId, SessionRevision,
};

use super::decode::decode_record;
use super::wire::{CODEC_VERSION, Decoder, Encoder, Wire};
use super::*;

fn label(value: &str) -> RevisionLabel {
    RevisionLabel::new(Some(value)).unwrap()
}

fn entity(value: u8) -> EntityId {
    EntityId::from_bytes(&[value; 16]).unwrap()
}

fn member(value: u8) -> MemberId {
    MemberId::from_bytes(&[value; 16]).unwrap()
}

fn revision(epoch: u64, sequence: u64) -> SessionRevision {
    SessionRevision::new(RecoveryEpoch::new(epoch).unwrap(), sequence)
}

fn basis() -> Basis {
    Basis {
        session: SessionId::from_bytes(&[1; 16]).unwrap(),
        run: RunId::from_bytes(&[2; 16]).unwrap(),
        revision: revision(2, 8),
    }
}

fn content() -> ContentReference {
    ContentReference {
        package: label("fixture-package-1"),
        entry: label("fixture-entry-1"),
    }
}

fn rule() -> RuleReference {
    RuleReference {
        catalog: label("fixture-catalog-1"),
        source: label("fixture-source-1"),
        entry: label("fixture-entry-1"),
        clause: label("fixture-clause-1"),
    }
}

fn pins() -> CheckpointPins {
    CheckpointPins {
        rules: RulesPins {
            mode: RulesMode::Standard2024,
            ruleset: label("fixture-rules-1"),
            catalog: label("fixture-catalog-1"),
            catalog_digest: ContentDigest([1; 32]),
            source_manifest: label("fixture-sources-1"),
            source_manifest_digest: ContentDigest([2; 32]),
            handler: label("fixture-handler-1"),
            handler_digest: ContentDigest([3; 32]),
        },
        content: ContentPins {
            content: label("fixture-content-1"),
            content_digest: ContentDigest([4; 32]),
            package: label("fixture-package-1"),
            package_digest: ContentDigest([5; 32]),
        },
        build: BuildIdentity::new(
            Some("fixture-source-1"),
            Some("fixture-native-1"),
            Some("fixture-wasm-1"),
            Some("fixture-config-1"),
            Some("fixture-content-1"),
        )
        .unwrap(),
    }
}

fn resource_constraints() -> Vec<ResourceConstraint> {
    vec![ResourceConstraint {
        owner: entity(4),
        resource: label("fixture-resource-1"),
        minimum: 0,
        maximum: 8,
        source: rule(),
    }]
}

fn limits() -> CheckpointLimits {
    CheckpointLimits {
        maximum_records: 100,
        maximum_text_bytes: 256,
        maximum_total_text_bytes: 1024,
        maximum_retained_bytes: 1024 * 1024,
    }
}

fn state() -> GameState {
    GameState {
        mode: ExecutionMode::Replay,
        logical_time: LogicalTime {
            ticks: 120,
            ticks_per_second: 10,
        },
        members: vec![MembershipLink {
            member: member(3),
            character: Some(entity(4)),
        }],
        entities: vec![WorldEntity {
            id: entity(4),
            definition: content(),
            location: None,
            position: Some(Position { x: 0, y: 0, z: 0 }),
            identity_revision: label("fixture-entity-1"),
        }],
        characters: vec![CharacterState {
            entity: entity(4),
            build: content(),
            owner: member(3),
            choices: vec![],
        }],
        resources: vec![ResourceState {
            owner: entity(4),
            resource: label("fixture-resource-1"),
            value: 4,
            minimum: 0,
            maximum: 8,
            source: rule(),
        }],
        inventory: vec![],
        facts: vec![],
        draws: vec![],
        decisions: vec![],
        pending: vec![],
        intents: vec![],
        timers: vec![],
        active_effects: vec![],
        knowledge: vec![],
        beliefs: vec![],
        memories: vec![],
        schedules: vec![],
        threats: vec![],
        relationships: vec![],
        conversations: vec![],
        obligations: vec![],
        narrative: NarrativeState {
            definition: content(),
            active_beats: vec![],
            completed_beats: vec![],
            open_threads: vec![],
            accepted_facts: vec![],
            remaining_budget: 0,
        },
        encounters: vec![],
        activity: vec![],
        tempo: TempoState {
            policy: content(),
            presentation_ticks: 0,
            intensity: 0,
            inertia: 0,
            fatigue: vec![],
        },
        presentation: vec![],
        continuity: continuity(),
    }
}

fn checkpoint(state: GameState) -> Result<Checkpoint, CheckpointError> {
    let rules = vec![rule()];
    let content_entries = vec![content()];
    let resource_constraints = resource_constraints();
    Checkpoint::new(
        CHECKPOINT_SCHEMA,
        basis(),
        pins(),
        state,
        ReferenceInventory {
            rules: &rules,
            content: &content_entries,
            resources: &resource_constraints,
            assets: &[],
        },
        limits(),
    )
}

fn fact(value: u8, ordinal: u32) -> GameFact {
    GameFact {
        id: FactId::from_bytes(&[value; 16]).unwrap(),
        revision: basis().revision,
        operation: OperationId::from_bytes(&[6; 16]).unwrap(),
        ordinal,
        cause: None,
        audience: AudienceScope::Shared,
        value: FactValue::ContentEvent {
            definition: content(),
            subjects: vec![entity(4)],
        },
    }
}

fn continuity() -> ContinuityState {
    ContinuityState {
        creation: vec![],
        simulation: vec![],
        catch_up: None,
        environment: vec![],
        travel: vec![],
        witnesses: vec![],
        rumors: vec![],
        journal: vec![],
        summaries: vec![],
        retrieval: vec![],
        retrieved: vec![],
        consolidation: vec![],
        npcs: vec![],
        hooks: vec![],
        arcs: vec![],
        remote: None,
        presence: vec![],
        audio: None,
        private_offers: vec![],
        knowledge_cues: vec![],
        moments: vec![],
        demands: vec![],
        asset_jobs: vec![],
        asset_dependencies: vec![],
        canonical_packs: vec![],
        shots: vec![],
        prefetch: None,
        scenes: vec![],
        item_origins: vec![],
        bookends: vec![],
        exports: vec![],
        critical_cues: vec![],
        content_candidates: vec![],
        content_admissions: vec![],
        recovery: RecoveryState {
            origin: None,
            retired_epochs: vec![],
            lost_ranges: vec![],
            suppression_generation: 0,
            redacted_records: vec![],
            unavailable_sources: vec![],
        },
    }
}
fn codec_limits() -> CodecLimits {
    CodecLimits {
        maximum_document_bytes: 1024 * 1024,
        maximum_allocated_bytes: 8 * 1024 * 1024,
        maximum_collection_items: 4096,
        maximum_text_bytes: 256,
    }
}
fn decode(
    bytes: &[u8],
    expected: Basis,
    admitted: &CheckpointPins,
) -> Result<Checkpoint, CodecError> {
    let rules = vec![rule()];
    let content_entries = vec![content()];
    let resources = resource_constraints();
    decode_checkpoint(
        bytes,
        expected,
        admitted,
        ReferenceInventory {
            rules: &rules,
            content: &content_entries,
            resources: &resources,
            assets: &[],
        },
        limits(),
        codec_limits(),
    )
}
fn recovery_source() -> crate::decision_adapter::RecoverySource {
    crate::decision_adapter::RecoverySource {
        rules: vec![rule()],
        content: vec![content()],
        resources: resource_constraints(),
        resource_resolver: None,
        assets: vec![],
        asset_resolver: None,
        limits: limits(),
    }
}

#[test]
fn recovery_resolver_replaces_fixed_inventory_for_original_decoded_state() {
    let original = checkpoint(state()).unwrap();
    let bytes = encode_checkpoint(&original, codec_limits()).unwrap();
    let mut recovery = recovery_source();
    assert_eq!(
        recovery
            .decode_checkpoint(&bytes, basis(), &pins(), codec_limits())
            .unwrap(),
        original
    );
    recovery.resources.clear();
    assert_eq!(
        recovery.decode_checkpoint(&bytes, basis(), &pins(), codec_limits()),
        Err(df_session::submission::RepositoryError::InvalidCandidate)
    );
    recovery.resource_resolver = Some(|decoded| {
        assert_eq!(decoded, &state());
        Ok(resource_constraints())
    });
    assert_eq!(
        recovery
            .decode_checkpoint(&bytes, basis(), &pins(), codec_limits())
            .unwrap(),
        original
    );
}

#[test]
fn recovery_resolver_errors_and_incomplete_inventory_fail_closed() {
    use df_session::submission::RepositoryError;
    let bytes = encode_checkpoint(&checkpoint(state()).unwrap(), codec_limits()).unwrap();
    let mut recovery = recovery_source();
    recovery.resource_resolver = Some(|_| Err(RepositoryError::Capacity));
    assert_eq!(
        recovery.decode_checkpoint(&bytes, basis(), &pins(), codec_limits()),
        Err(RepositoryError::Capacity)
    );
    recovery.resource_resolver = Some(|_| Ok(vec![]));
    assert_eq!(
        recovery.decode_checkpoint(&bytes, basis(), &pins(), codec_limits()),
        Err(RepositoryError::InvalidCandidate)
    );
    recovery.resource_resolver = Some(|_| {
        let mut resources = resource_constraints();
        resources[0].maximum = 7;
        Ok(resources)
    });
    assert_eq!(
        recovery.decode_checkpoint(&bytes, basis(), &pins(), codec_limits()),
        Err(RepositoryError::InvalidCandidate)
    );
}

#[test]
fn recovery_resolver_runs_only_after_complete_bounded_decode() {
    let bytes = encode_checkpoint(&checkpoint(state()).unwrap(), codec_limits()).unwrap();
    let mut recovery = recovery_source();
    recovery.resource_resolver = Some(|_| panic!("resolver reached before bounded decode"));
    recovery.asset_resolver = Some(|_| panic!("asset resolver reached before bounded decode"));
    let mut too_small = codec_limits();
    too_small.maximum_allocated_bytes = 1;
    for (bytes, bounds) in [
        (bytes.as_slice(), too_small),
        (&bytes[..bytes.len() - 1], codec_limits()),
    ] {
        assert_eq!(
            recovery.decode_checkpoint(bytes, basis(), &pins(), bounds),
            Err(df_session::submission::RepositoryError::InvalidCandidate)
        );
    }
    let mut trailing = bytes;
    trailing.push(0);
    assert!(
        recovery
            .decode_checkpoint(&trailing, basis(), &pins(), codec_limits())
            .is_err()
    );
}

#[test]
fn trusted_asset_resolver_registers_exact_appearances_for_recovery_and_candidates() {
    use df_session::submission::RepositoryError;
    let asset = AssetReference {
        key: label("fixture-approved-portrait"),
        digest: ContentDigest([27; 32]),
        byte_length: 123,
        kind: AssetKind::Image,
    };
    let mut state = appearance_state(Some(appearance()));
    state.continuity.canonical_packs[0].identities[0]
        .appearances
        .push(asset.clone());
    let original = Checkpoint::new(
        CHECKPOINT_SCHEMA,
        basis(),
        pins(),
        state,
        ReferenceInventory {
            rules: &[rule()],
            content: &[content()],
            resources: &resource_constraints(),
            assets: std::slice::from_ref(&asset),
        },
        limits(),
    )
    .unwrap();
    let bytes = encode_checkpoint(&original, codec_limits()).unwrap();
    let mut recovery = recovery_source();
    assert_eq!(
        recovery.decode_checkpoint(&bytes, basis(), &pins(), codec_limits()),
        Err(RepositoryError::InvalidCandidate)
    );
    recovery.asset_resolver = Some(|state| {
        let asset = &state.continuity.canonical_packs[0].identities[0].appearances[0];
        if asset.key != label("fixture-approved-portrait")
            || asset.digest != ContentDigest([27; 32])
            || asset.byte_length != 123
            || asset.kind != AssetKind::Image
        {
            return Err(RepositoryError::InvalidCandidate);
        }
        Ok(vec![asset.clone()])
    });
    assert_eq!(
        recovery
            .decode_checkpoint(&bytes, basis(), &pins(), codec_limits())
            .unwrap(),
        original
    );
    assert_eq!(
        recovery
            .encode_candidate(&original, &pins(), codec_limits())
            .unwrap(),
        bytes
    );
    recovery.asset_resolver = Some(|_| Err(RepositoryError::Capacity));
    assert_eq!(
        recovery.decode_checkpoint(&bytes, basis(), &pins(), codec_limits()),
        Err(RepositoryError::Capacity)
    );
    recovery.asset_resolver = Some(|_| Ok(vec![]));
    assert_eq!(
        recovery.decode_checkpoint(&bytes, basis(), &pins(), codec_limits()),
        Err(RepositoryError::InvalidCandidate)
    );
    recovery.asset_resolver = Some(|_| {
        Ok(vec![AssetReference {
            key: label("fixture-approved-portrait"),
            digest: ContentDigest([28; 32]),
            byte_length: 123,
            kind: AssetKind::Image,
        }])
    });
    assert_eq!(
        recovery.decode_checkpoint(&bytes, basis(), &pins(), codec_limits()),
        Err(RepositoryError::InvalidCandidate)
    );
    recovery.asset_resolver = Some(|_| {
        Ok(vec![AssetReference {
            key: label("fixture-approved-portrait"),
            digest: ContentDigest([27; 32]),
            byte_length: 124,
            kind: AssetKind::Image,
        }])
    });
    assert_eq!(
        recovery.encode_candidate(&original, &pins(), codec_limits()),
        Err(RepositoryError::InvalidCandidate)
    );
    recovery.asset_resolver = Some(|_| {
        Ok(vec![
            AssetReference {
                key: label("fixture-approved-portrait"),
                digest: ContentDigest([27; 32]),
                byte_length: 123,
                kind: AssetKind::Image,
            };
            101
        ])
    });
    recovery.limits.maximum_records = 100;
    assert_eq!(
        recovery.decode_checkpoint(&bytes, basis(), &pins(), codec_limits()),
        Err(RepositoryError::InvalidCandidate)
    );
}

fn value_round_trip<T: Wire + std::fmt::Debug + PartialEq>(value: &T) {
    let bounds = codec_limits();
    let mut output = Encoder {
        bytes: Vec::new(),
        maximum: bounds.maximum_document_bytes,
        allocation_remaining: bounds.maximum_allocated_bytes,
        allocation_limit: bounds.maximum_allocated_bytes,
        items_remaining: bounds.maximum_collection_items,
        items_limit: bounds.maximum_collection_items,
        maximum_text_bytes: bounds.maximum_text_bytes,
    };
    value.write(&mut output).unwrap();
    let mut input = Decoder {
        bytes: &output.bytes,
        offset: 0,
        allocation_remaining: bounds.maximum_allocated_bytes,
        allocation_limit: bounds.maximum_allocated_bytes,
        items_remaining: bounds.maximum_collection_items,
        items_limit: bounds.maximum_collection_items,
        maximum_text_bytes: bounds.maximum_text_bytes,
    };
    assert_eq!(T::read(&mut input).unwrap(), *value);
    assert_eq!(input.offset, output.bytes.len());
}

#[test]
fn recovery_epoch_wire_preserves_nonzero_full_unsigned_domain() {
    value_round_trip(&RecoveryEpoch::new(1).unwrap());
    value_round_trip(&RecoveryEpoch::new(u64::MAX).unwrap());
    value_round_trip(&vec![
        RecoveryEpoch::new(1).unwrap(),
        RecoveryEpoch::new(u64::MAX).unwrap(),
    ]);
    let bounds = codec_limits();
    let mut output = Encoder {
        bytes: Vec::new(),
        maximum: 8,
        allocation_remaining: bounds.maximum_allocated_bytes,
        allocation_limit: bounds.maximum_allocated_bytes,
        items_remaining: bounds.maximum_collection_items,
        items_limit: bounds.maximum_collection_items,
        maximum_text_bytes: bounds.maximum_text_bytes,
    };
    RecoveryEpoch::new(u64::MAX)
        .unwrap()
        .write(&mut output)
        .unwrap();
    assert_eq!(output.bytes, u64::MAX.to_be_bytes());
    for bytes in [&[0_u8; 8][..], &[0_u8; 7][..]] {
        let mut input = Decoder {
            bytes,
            offset: 0,
            allocation_remaining: bounds.maximum_allocated_bytes,
            allocation_limit: bounds.maximum_allocated_bytes,
            items_remaining: bounds.maximum_collection_items,
            items_limit: bounds.maximum_collection_items,
            maximum_text_bytes: bounds.maximum_text_bytes,
        };
        assert_eq!(
            RecoveryEpoch::read(&mut input),
            Err(if bytes.len() == 8 {
                CodecError::InvalidValue
            } else {
                CodecError::Truncated
            })
        );
    }
}
#[test]
fn startup_configuration_diagnostics_read_real_codec_and_preserve_resume_refusal() {
    let checkpoint = checkpoint(state()).unwrap();
    let bytes = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
    assert_eq!(
        decode_checkpoint_configuration(&bytes, codec_limits()).unwrap(),
        *checkpoint
            .pins()
            .build
            .revision(BuildRevision::Configuration)
    );
    let mut current = checkpoint.pins().clone();
    current.build = BuildIdentity::new(
        Some("source"),
        Some("native"),
        Some("wasm"),
        Some("config:t-new:p-new"),
        Some("content"),
    )
    .unwrap();
    assert_ne!(
        decode_checkpoint_configuration(&bytes, codec_limits()).unwrap(),
        *current.build.revision(BuildRevision::Configuration)
    );
    assert!(decode(&bytes, checkpoint.basis(), &current).is_err());
    for end in [0, 5, 20] {
        assert!(decode_checkpoint_configuration(&bytes[..end], codec_limits()).is_err());
    }
    let mut bounds = codec_limits();
    bounds.maximum_document_bytes = bytes.len() - 1;
    assert_eq!(
        decode_checkpoint_configuration(&bytes, bounds),
        Err(CodecError::Capacity)
    );
}

#[test]
fn complete_recovery_state_preserves_retired_epochs_exactly() {
    let mut supplied = state();
    supplied.continuity.recovery.retired_epochs = vec![RecoveryEpoch::new(1).unwrap()];
    let checkpoint = checkpoint(supplied).unwrap();
    let bytes = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
    assert_eq!(
        decode(&bytes, checkpoint.basis(), checkpoint.pins()).unwrap(),
        checkpoint
    );
}
fn appearance_state(appearance: Option<CharacterAppearance>) -> GameState {
    let mut supplied = state();
    supplied.continuity.canonical_packs.push(CanonicalPack {
        revision: label("fixture-pack-1"),
        digest: ContentDigest([12; 32]),
        bible: VisualBible {
            revision: label("fixture-bible-1"),
            definition: content(),
            palette: vec![],
            style: "fixture style".to_owned(),
            references: vec![],
        },
        identities: vec![EntityIdentityRevision {
            entity: entity(4),
            revision: label("fixture-identity-1"),
            character_appearance: appearance,
            source_facts: vec![],
            appearances: vec![],
            voice: None,
            sound: vec![],
        }],
    });
    supplied
}

fn appearance() -> CharacterAppearance {
    CharacterAppearance {
        features: "Copper curls and a scar over the left eyebrow.".to_owned(),
        outfit: "A green coat with silver clasps.".to_owned(),
        outfit_revision: label("fixture-outfit-2"),
    }
}

#[test]
fn optional_character_appearance_survives_complete_checkpoint_round_trip() {
    for appearance in [None, Some(appearance())] {
        let checkpoint = checkpoint(appearance_state(appearance)).unwrap();
        let bytes = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
        assert_eq!(&bytes[4..6], &CODEC_VERSION.to_be_bytes());
        let restored = decode(&bytes, checkpoint.basis(), checkpoint.pins()).unwrap();
        assert_eq!(restored, checkpoint);
        assert_eq!(encode_checkpoint(&restored, codec_limits()).unwrap(), bytes);
    }
}

#[test]
fn legacy_codec_refuses_instead_of_defaulting_character_appearance() {
    let checkpoint = checkpoint(appearance_state(Some(appearance()))).unwrap();
    let original = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
    for version in [1_u16, 2_u16, u16::MAX] {
        let mut bytes = original.clone();
        bytes[4..6].copy_from_slice(&version.to_be_bytes());
        assert_eq!(
            decode(&bytes, checkpoint.basis(), checkpoint.pins()),
            Err(CodecError::UnsupportedCodec)
        );
    }
}

#[test]
fn malformed_and_oversized_character_appearance_storage_refuses() {
    for (bytes, expected) in [
        (vec![2], CodecError::InvalidValue),
        (vec![1, 0, 0, 0, 1, 255], CodecError::InvalidValue),
        (vec![1, 0, 0, 0, 2, b'a'], CodecError::Truncated),
        (vec![1, 0, 0, 1, 1], CodecError::Capacity),
        (
            vec![1, 0, 0, 0, 1, b'a', 0, 0, 0, 1, b'b', 0, 0],
            CodecError::InvalidValue,
        ),
    ] {
        let bounds = codec_limits();
        let mut input = Decoder {
            bytes: &bytes,
            offset: 0,
            allocation_remaining: bounds.maximum_allocated_bytes,
            allocation_limit: bounds.maximum_allocated_bytes,
            items_remaining: bounds.maximum_collection_items,
            items_limit: bounds.maximum_collection_items,
            maximum_text_bytes: bounds.maximum_text_bytes,
        };
        assert_eq!(
            Option::<CharacterAppearance>::read(&mut input),
            Err(expected)
        );
    }
}

#[test]
fn character_appearance_encode_caps_and_canonical_text_validation_remain_required() {
    for field in [0, 1] {
        let mut appearance = appearance();
        if field == 0 {
            appearance.features = "x".repeat(codec_limits().maximum_text_bytes + 1);
        } else {
            appearance.outfit = "x".repeat(codec_limits().maximum_text_bytes + 1);
        }
        let bounds = codec_limits();
        let mut output = Encoder {
            bytes: Vec::new(),
            maximum: bounds.maximum_document_bytes,
            allocation_remaining: bounds.maximum_allocated_bytes,
            allocation_limit: bounds.maximum_allocated_bytes,
            items_remaining: bounds.maximum_collection_items,
            items_limit: bounds.maximum_collection_items,
            maximum_text_bytes: bounds.maximum_text_bytes,
        };
        assert_eq!(appearance.write(&mut output), Err(CodecError::Capacity));
    }
    let mut empty = appearance();
    empty.features = " ".to_owned();
    assert_eq!(
        checkpoint(appearance_state(Some(empty))),
        Err(CheckpointError::InvalidReference)
    );
}

#[test]
fn persisted_checkpoint_codec_matches_complete_current_envelope() {
    let checkpoint = checkpoint(appearance_state(Some(appearance()))).unwrap();
    let document = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
    assert_eq!(STORAGE_CODEC_VERSION, 3);
    assert_eq!(checkpoint.schema(), CHECKPOINT_SCHEMA);
    assert_eq!(
        validate_storage_format(STORAGE_CODEC_VERSION, b"DFCP", &document),
        Ok(())
    );
    assert_eq!(
        decode(&document, checkpoint.basis(), checkpoint.pins()).unwrap(),
        checkpoint
    );
    assert_eq!(
        validate_storage_format(1, b"DFCP", &document),
        Err(CodecError::UnsupportedCodec)
    );
    assert_eq!(
        validate_storage_format(4, b"DFCP", &document),
        Err(CodecError::UnsupportedCodec)
    );
    assert_eq!(
        validate_storage_format(2, b"DFCP", &document),
        Err(CodecError::UnsupportedCodec)
    );
    let mut legacy = document;
    legacy[4..6].copy_from_slice(&1_u16.to_be_bytes());
    assert_eq!(
        validate_storage_format(1, b"DFCP", &legacy),
        Err(CodecError::UnsupportedCodec)
    );
    assert_eq!(
        validate_storage_format(STORAGE_CODEC_VERSION, b"DFCP", &legacy),
        Err(CodecError::UnsupportedCodec)
    );
}

#[test]
fn stored_record_formats_refuse_mismatched_metadata_magic_and_header() {
    for magic in [b"DFFA", b"DFRC", b"DFIT"] {
        let mut document = magic.to_vec();
        document.extend_from_slice(&CODEC_VERSION.to_be_bytes());
        assert_eq!(
            validate_storage_format(STORAGE_CODEC_VERSION, magic, &document),
            Ok(())
        );
        assert_eq!(
            validate_storage_format(1, magic, &document),
            Err(CodecError::UnsupportedCodec)
        );
        assert_eq!(
            validate_storage_format(STORAGE_CODEC_VERSION, b"DFCP", &document),
            Err(CodecError::UnsupportedCodec)
        );
        assert_eq!(
            validate_storage_format(2, magic, &document),
            Err(CodecError::UnsupportedCodec)
        );
        document[4..6].copy_from_slice(&1_u16.to_be_bytes());
        assert_eq!(
            validate_storage_format(STORAGE_CODEC_VERSION, magic, &document),
            Err(CodecError::UnsupportedCodec)
        );
        assert_eq!(
            validate_storage_format(STORAGE_CODEC_VERSION, magic, &document[..5]),
            Err(CodecError::Truncated)
        );
    }
}

#[test]
fn complete_owned_checkpoint_round_trips_exactly() {
    let checkpoint = checkpoint(state()).unwrap();
    let bytes = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
    let restored = decode(&bytes, checkpoint.basis(), checkpoint.pins()).unwrap();
    assert_eq!(restored, checkpoint);
    assert_eq!(encode_checkpoint(&restored, codec_limits()).unwrap(), bytes);
}

#[test]
fn social_axes_npc_refs_and_obligation_lineage_round_trip_exactly() {
    let authored = |name: &str| ContentReference {
        package: content().package,
        entry: label(name),
    };
    let axis_sources: Vec<_> = [
        "trust-source",
        "affection-source",
        "respect-source",
        "fear-source",
        "suspicion-source",
        "debt-source",
        "familiarity-source",
    ]
    .into_iter()
    .map(authored)
    .collect();
    let role = authored("npc-role");
    let goal = authored("npc-goal");
    let need = authored("npc-need");
    let fear = authored("npc-fear");
    let agreement_source = authored("explicit-agreement");
    let terms = authored("agreement-terms");
    let action_sources = [
        authored("agreement-fulfilled"),
        authored("agreement-broken"),
        authored("agreement-expired"),
        authored("agreement-cancelled"),
    ];
    let mut content_entries = vec![
        content(),
        role.clone(),
        goal.clone(),
        need.clone(),
        fear.clone(),
        agreement_source.clone(),
        terms.clone(),
    ];
    content_entries.extend(axis_sources.iter().cloned());
    content_entries.extend(action_sources.iter().cloned());
    let rules = vec![rule()];
    let resources = resource_constraints();

    let mut state = state();
    let mut target = state.entities[0].clone();
    target.id = entity(5);
    state.entities.push(target);
    let axis_policy = label("accepted-axis-policy");
    let mut axis_facts = Vec::new();
    for (index, source) in axis_sources.iter().enumerate().skip(1) {
        let mut accepted = fact(80 + index as u8, (index - 1) as u32);
        accepted.value = FactValue::ContentEvent {
            definition: source.clone(),
            subjects: vec![entity(4), entity(5)],
        };
        axis_facts.push(accepted.id);
        state.facts.push(accepted);
    }
    state.decisions.push(AcceptedDecision {
        operation: OperationId::from_bytes(&[6; 16]).unwrap(),
        revision: basis().revision,
        facts: axis_facts.clone(),
        draws: vec![],
        effects: vec![],
        source_policy: axis_policy.clone(),
        semantic_output: None,
    });
    let mut agreement_fact = fact(72, 0);
    agreement_fact.operation = OperationId::from_bytes(&[7; 16]).unwrap();
    agreement_fact.value = FactValue::ContentEvent {
        definition: agreement_source.clone(),
        subjects: vec![entity(4), entity(5)],
    };
    state.facts.push(agreement_fact.clone());
    let agreement_policy = label("accepted-agreement-policy");
    state.decisions.push(AcceptedDecision {
        operation: agreement_fact.operation,
        revision: agreement_fact.revision,
        facts: vec![agreement_fact.id],
        draws: vec![],
        effects: vec![],
        source_policy: agreement_policy.clone(),
        semantic_output: None,
    });
    let accepted_axis = |index: usize| RelationshipAxisState {
        value: label(&format!("axis-value-{index}")),
        provenance: RelationshipAxisProvenance::AcceptedFact {
            source: axis_sources[index].clone(),
            fact: axis_facts[index - 1],
            source_policy: axis_policy.clone(),
            witness: None,
        },
    };
    state.relationships.push(Relationship {
        subject: entity(4),
        object: entity(5),
        policy: content(),
        state: label("authored-category"),
        trust: RelationshipAxisState {
            value: label("axis-value-0"),
            provenance: RelationshipAxisProvenance::AuthoredBaseline {
                source: axis_sources[0].clone(),
            },
        },
        affection: accepted_axis(1),
        respect: accepted_axis(2),
        fear: accepted_axis(3),
        suspicion: accepted_axis(4),
        debt: accepted_axis(5),
        familiarity: accepted_axis(6),
    });
    state.continuity.npcs.push(NpcState {
        entity: entity(4),
        role,
        personality: content(),
        motivations: vec![content()],
        goals: vec![goal],
        needs: vec![need],
        fears: vec![fear],
        known_facts: axis_facts,
        beliefs: vec![],
        secrets: vec![],
    });
    state.obligations.push(Obligation {
        id: RecordId::from_bytes(&[72; 16]).unwrap(),
        obligor: entity(4),
        beneficiary: entity(5),
        definition: agreement_source.clone(),
        terms,
        due: Some(state.logical_time),
        agreement: ObligationAgreement {
            source: agreement_source,
            fact: agreement_fact.id,
            source_policy: agreement_policy,
            at: state.logical_time,
        },
        status: ObligationStatus::Active,
        transition: None,
    });

    let assert_round_trip = |state: GameState| {
        let checkpoint = Checkpoint::new(
            CHECKPOINT_SCHEMA,
            basis(),
            pins(),
            state,
            ReferenceInventory {
                rules: &rules,
                content: &content_entries,
                resources: &resources,
                assets: &[],
            },
            limits(),
        )
        .unwrap();
        let bytes = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
        let restored = decode_checkpoint(
            &bytes,
            basis(),
            &pins(),
            ReferenceInventory {
                rules: &rules,
                content: &content_entries,
                resources: &resources,
                assets: &[],
            },
            limits(),
            codec_limits(),
        )
        .unwrap();
        assert_eq!(restored, checkpoint);
        assert_eq!(encode_checkpoint(&restored, codec_limits()).unwrap(), bytes);
    };
    assert_round_trip(state.clone());

    for (index, (status, action)) in [
        (ObligationStatus::Fulfilled, ObligationAction::Fulfill),
        (ObligationStatus::Broken, ObligationAction::Break),
        (ObligationStatus::Expired, ObligationAction::Expire),
        (ObligationStatus::Cancelled, ObligationAction::Cancel),
    ]
    .into_iter()
    .enumerate()
    {
        let mut terminal = state.clone();
        let mut action_fact = fact(91 + index as u8, 0);
        action_fact.operation = OperationId::from_bytes(&[90 + index as u8; 16]).unwrap();
        action_fact.cause = Some(agreement_fact.id);
        action_fact.value = FactValue::ContentEvent {
            definition: action_sources[index].clone(),
            subjects: vec![entity(4), entity(5)],
        };
        terminal.facts.push(action_fact.clone());
        let action_policy = label(&format!("accepted-action-policy-{index}"));
        terminal.decisions.push(AcceptedDecision {
            operation: action_fact.operation,
            revision: action_fact.revision,
            facts: vec![action_fact.id],
            draws: vec![],
            effects: vec![],
            source_policy: action_policy.clone(),
            semantic_output: None,
        });
        terminal.obligations[0].status = status;
        terminal.obligations[0].transition = Some(ObligationTransition {
            action,
            source: action_sources[index].clone(),
            fact: action_fact.id,
            source_policy: action_policy,
            at: terminal.logical_time,
        });
        assert_round_trip(terminal);
    }
}
#[test]
fn canonical_facts_actual_draws_and_unknown_intents_round_trip_without_reconstruction() {
    let mut supplied = state();
    supplied.facts.push(fact(7, 0));
    let draw = ActualDraw {
        operation: OperationId::from_bytes(&[6; 16]).unwrap(),
        ordinal: 0,
        resolution: ResolutionId::from_bytes(&[7; 16]).unwrap(),
        window: WindowId::from_bytes(&[8; 16]).unwrap(),
        sides: 20,
        value: 13,
        source: rule(),
    };
    supplied.draws.push(draw);
    supplied.intents.push(DurableIntent {
        id: EffectId::from_bytes(&[11; 16]).unwrap(),
        basis: basis(),
        operation: OperationId::from_bytes(&[6; 16]).unwrap(),
        slot: 0,
        kind: EffectKind::RunAi,
        job: Some(JobId::from_bytes(&[12; 16]).unwrap()),
        timer: None,
        generation: 2,
        status: DurableStatus::SentUnknown,
        definition: content(),
    });
    let checkpoint = checkpoint(supplied).unwrap();
    let bytes = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
    assert_eq!(
        decode(&bytes, checkpoint.basis(), checkpoint.pins()).unwrap(),
        checkpoint
    );
}
#[test]
fn full_unsigned_epoch_sequence_and_signed_position_round_trip() {
    let mut supplied = state();
    supplied.entities[0].position = Some(Position {
        x: i64::MIN,
        y: i64::MAX,
        z: -1,
    });
    let expected = Basis {
        revision: revision(u64::MAX, u64::MAX),
        ..basis()
    };
    let rules = vec![rule()];
    let entries = vec![content()];
    let resources = resource_constraints();
    let checkpoint = Checkpoint::new(
        CHECKPOINT_SCHEMA,
        expected,
        pins(),
        supplied,
        ReferenceInventory {
            rules: &rules,
            content: &entries,
            resources: &resources,
            assets: &[],
        },
        limits(),
    )
    .unwrap();
    let bytes = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
    assert_eq!(
        decode(&bytes, expected, checkpoint.pins()).unwrap(),
        checkpoint
    );
}
#[test]
fn every_truncated_boundary_and_trailing_storage_byte_refuses() {
    let checkpoint = checkpoint(state()).unwrap();
    let bytes = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
    for end in 0..bytes.len() {
        assert!(
            decode(&bytes[..end], basis(), &pins()).is_err(),
            "offset {end}"
        );
    }
    let mut trailing = bytes;
    trailing.push(0);
    assert_eq!(
        decode(&trailing, basis(), &pins()),
        Err(CodecError::TrailingBytes)
    );
}
#[test]
fn unknown_document_and_model_versions_refuse() {
    let checkpoint = checkpoint(state()).unwrap();
    let bytes = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
    for offset in [0, 5] {
        let mut changed = bytes.clone();
        changed[offset] = 255;
        assert_eq!(
            decode(&changed, basis(), &pins()),
            Err(CodecError::UnsupportedCodec)
        );
    }
    for schema in [1, 255] {
        let mut changed = bytes.clone();
        changed[7] = schema;
        assert_eq!(
            decode(&changed, basis(), &pins()),
            Err(CodecError::Checkpoint(CheckpointError::UnsupportedSchema))
        );
    }
}

#[test]
fn six_member_checkpoint_recovers_five_thousand_decisions_within_bounds() {
    let started = std::time::Instant::now();
    let mut supplied = state();
    for member_id in 4..=8 {
        supplied.members.push(MembershipLink {
            member: member(member_id),
            character: None,
        });
    }
    for sequence in 1..=5_000_u64 {
        let mut operation_bytes = [0; 16];
        operation_bytes[8..].copy_from_slice(&sequence.to_be_bytes());
        supplied.decisions.push(AcceptedDecision {
            operation: OperationId::from_bytes(&operation_bytes).unwrap(),
            revision: revision(1, sequence),
            facts: vec![],
            draws: vec![],
            effects: vec![],
            source_policy: label("fixture-policy-1"),
            semantic_output: None,
        });
    }
    let expected = Basis {
        revision: revision(1, 5_000),
        ..basis()
    };
    let rules = vec![rule()];
    let content_entries = vec![content()];
    let resources = resource_constraints();
    let checkpoint = Checkpoint::new(
        CHECKPOINT_SCHEMA,
        expected,
        pins(),
        supplied,
        ReferenceInventory {
            rules: &rules,
            content: &content_entries,
            resources: &resources,
            assets: &[],
        },
        CheckpointLimits {
            maximum_records: 12_000,
            maximum_text_bytes: 256,
            maximum_total_text_bytes: 32 * 1024 * 1024,
            maximum_retained_bytes: 16 * 1024 * 1024,
        },
    )
    .unwrap();
    let mut bounds = codec_limits();
    bounds.maximum_document_bytes = 4 * 1024 * 1024;
    bounds.maximum_allocated_bytes = 24 * 1024 * 1024;
    bounds.maximum_collection_items = 12_000;

    let bytes = encode_checkpoint(&checkpoint, bounds).unwrap();
    let restored = decode_checkpoint(
        &bytes,
        expected,
        checkpoint.pins(),
        ReferenceInventory {
            rules: &rules,
            content: &content_entries,
            resources: &resources,
            assets: &[],
        },
        CheckpointLimits {
            maximum_records: 12_000,
            maximum_text_bytes: 256,
            maximum_total_text_bytes: 32 * 1024 * 1024,
            maximum_retained_bytes: 16 * 1024 * 1024,
        },
        bounds,
    )
    .unwrap();

    assert!(bytes.len() <= bounds.maximum_document_bytes);
    assert_eq!(restored.state().members.len(), 6);
    assert_eq!(restored.state().decisions.len(), 5_000);
    assert_eq!(restored, checkpoint);
    eprintln!(
        "SAVE-04 decisions=5000 members=6 document_bytes={} combined_encode_decode_ms={}",
        bytes.len(),
        started.elapsed().as_millis()
    );
}
#[test]
fn row_basis_and_admitted_pins_cannot_be_overwritten_by_envelope() {
    let checkpoint = checkpoint(state()).unwrap();
    let bytes = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
    let mut expected = basis();
    expected.run = RunId::from_bytes(&[99; 16]).unwrap();
    assert_eq!(
        decode(&bytes, expected, &pins()),
        Err(CodecError::Checkpoint(CheckpointError::WrongRun))
    );
    expected = basis();
    expected.revision = revision(3, 8);
    assert_eq!(
        decode(&bytes, expected, &pins()),
        Err(CodecError::Checkpoint(CheckpointError::StaleBasis))
    );
    let mut admitted = pins();
    admitted.content.package_digest = ContentDigest([99; 32]);
    assert_eq!(
        decode(&bytes, basis(), &admitted),
        Err(CodecError::Checkpoint(CheckpointError::ContentMismatch))
    );
}
#[test]
fn missing_trusted_inventory_refuses_otherwise_well_formed_envelope() {
    let checkpoint = checkpoint(state()).unwrap();
    let bytes = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
    let result = decode_checkpoint(
        &bytes,
        basis(),
        &pins(),
        ReferenceInventory {
            rules: &[],
            content: &[],
            resources: &[],
            assets: &[],
        },
        limits(),
        codec_limits(),
    );
    assert_eq!(
        result,
        Err(CodecError::Checkpoint(CheckpointError::InvalidReference))
    );
}
#[test]
fn decode_length_and_collection_budget_fail_before_allocation() {
    let data = u32::MAX.to_be_bytes();
    let mut input = Decoder {
        bytes: &data,
        offset: 0,
        allocation_remaining: 64,
        allocation_limit: 64,
        items_remaining: 8,
        items_limit: 8,
        maximum_text_bytes: 32,
    };
    assert_eq!(Vec::<String>::read(&mut input), Err(CodecError::Capacity));
    assert_eq!(input.offset, 4);
    assert_eq!(input.allocation_remaining, 64);
}
#[test]
fn output_and_input_document_capacity_are_independently_enforced() {
    let checkpoint = checkpoint(state()).unwrap();
    let mut bounds = codec_limits();
    bounds.maximum_document_bytes = 7;
    assert_eq!(
        encode_checkpoint(&checkpoint, bounds),
        Err(CodecError::Capacity)
    );
    let bytes = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
    let result = decode_checkpoint(
        &bytes,
        basis(),
        &pins(),
        ReferenceInventory {
            rules: &[],
            content: &[],
            resources: &[],
            assets: &[],
        },
        limits(),
        bounds,
    );
    assert_eq!(result, Err(CodecError::Capacity));
}
#[test]
fn unicode_private_text_and_typed_audiences_remain_exact() {
    value_round_trip(&AudienceScope::Members(vec![member(3), member(4)]));
    value_round_trip(&"private é 日本語".to_owned());
    value_round_trip(&AudioDestination::PrivateListener {
        member: member(3),
        binding: ClientBindingId::from_bytes(&[5; 16]).unwrap(),
    });
}
#[test]
fn unknown_enum_option_boolean_and_invalid_utf8_are_typed_failures() {
    let mut input = Decoder {
        bytes: &[0, 99],
        offset: 0,
        allocation_remaining: 64,
        allocation_limit: 64,
        items_remaining: 8,
        items_limit: 8,
        maximum_text_bytes: 32,
    };
    assert_eq!(
        DurableStatus::read(&mut input),
        Err(CodecError::InvalidValue)
    );
    input = Decoder {
        bytes: &[2],
        offset: 0,
        allocation_remaining: 64,
        allocation_limit: 64,
        items_remaining: 8,
        items_limit: 8,
        maximum_text_bytes: 32,
    };
    assert_eq!(bool::read(&mut input), Err(CodecError::InvalidValue));
    input.offset = 0;
    assert_eq!(
        Option::<u64>::read(&mut input),
        Err(CodecError::InvalidValue)
    );
    input = Decoder {
        bytes: &[0, 0, 0, 1, 255],
        offset: 0,
        allocation_remaining: 64,
        allocation_limit: 64,
        items_remaining: 8,
        items_limit: 8,
        maximum_text_bytes: 32,
    };
    assert_eq!(String::read(&mut input), Err(CodecError::InvalidValue));
}

#[test]
fn canonical_receipt_round_trip_preserves_semantics_and_exact_scope() {
    let operation = OperationId::from_bytes(&[6; 16]).unwrap();
    let decision = AcceptedDecision {
        operation,
        revision: basis().revision,
        facts: vec![],
        draws: vec![],
        effects: vec![],
        source_policy: label("fixture-policy"),
        semantic_output: Some("private é 日本語".to_owned()),
    };
    let receipt = df_session::submission::DecisionReceipt::new(basis(), decision, 4096).unwrap();
    let bytes = encode_receipt(&receipt, codec_limits()).unwrap();
    assert_eq!(
        decode_receipt(&bytes, basis().session, operation, 4096, codec_limits()).unwrap(),
        receipt
    );
    assert_eq!(
        decode_receipt(
            &bytes,
            SessionId::from_bytes(&[99; 16]).unwrap(),
            operation,
            4096,
            codec_limits()
        ),
        Err(CodecError::InvalidValue)
    );
    assert_eq!(
        decode_receipt(
            &bytes,
            basis().session,
            OperationId::from_bytes(&[99; 16]).unwrap(),
            4096,
            codec_limits()
        ),
        Err(CodecError::InvalidValue)
    );
    assert_eq!(
        decode_receipt(&bytes, basis().session, operation, 1, codec_limits()),
        Err(CodecError::InvalidValue)
    );
    for end in 0..bytes.len() {
        assert!(
            decode_receipt(
                &bytes[..end],
                basis().session,
                operation,
                4096,
                codec_limits()
            )
            .is_err()
        );
    }
}

#[test]
fn standalone_fact_and_intent_documents_keep_their_actual_domain_records() {
    let fact = fact(7, 0);
    let bytes = encode_fact(&fact, codec_limits()).unwrap();
    assert_eq!(
        decode_record::<GameFact>(b"DFFA", &bytes, codec_limits()).unwrap(),
        fact
    );
    assert_eq!(
        decode_record::<GameFact>(b"DFIT", &bytes, codec_limits()),
        Err(CodecError::UnsupportedCodec)
    );
    let intent = DurableIntent {
        id: EffectId::from_bytes(&[11; 16]).unwrap(),
        basis: basis(),
        operation: OperationId::from_bytes(&[6; 16]).unwrap(),
        slot: u32::MAX,
        kind: EffectKind::CancelJob,
        job: Some(JobId::from_bytes(&[12; 16]).unwrap()),
        timer: None,
        generation: u64::MAX,
        status: DurableStatus::Pending,
        definition: content(),
    };
    let bytes = encode_intent(&intent, codec_limits()).unwrap();
    assert_eq!(
        decode_record::<DurableIntent>(b"DFIT", &bytes, codec_limits()).unwrap(),
        intent
    );
}

#[test]
fn allocated_capacity_and_collection_budget_are_finite_on_valid_documents() {
    let checkpoint = checkpoint(state()).unwrap();
    let bytes = encode_checkpoint(&checkpoint, codec_limits()).unwrap();
    let mut bounds = codec_limits();
    bounds.maximum_allocated_bytes = 1;
    assert_eq!(
        encode_checkpoint(&checkpoint, bounds),
        Err(CodecError::Capacity)
    );
    let rules = vec![rule()];
    let entries = vec![content()];
    let resources = resource_constraints();
    assert_eq!(
        decode_checkpoint(
            &bytes,
            basis(),
            &pins(),
            ReferenceInventory {
                rules: &rules,
                content: &entries,
                resources: &resources,
                assets: &[]
            },
            limits(),
            bounds
        ),
        Err(CodecError::Capacity)
    );
    bounds = codec_limits();
    bounds.maximum_collection_items = 1;
    assert_eq!(
        encode_checkpoint(&checkpoint, bounds),
        Err(CodecError::Capacity)
    );
}

mod knowledge_provenance_contract {
    use super::*;

    fn provenance_state() -> GameState {
        let mut s = state();
        let mut cause = fact(70, 0);
        cause.revision = revision(1, 3);
        let mut outcome = fact(71, 1);
        outcome.revision = cause.revision;
        outcome.cause = Some(cause.id);
        outcome.value = FactValue::ResourceChanged {
            entity: entity(4),
            resource: label("fixture-resource-1"),
            before: 5,
            after: 4,
            source: rule(),
        };
        let mut speech = fact(77, 2);
        speech.revision = cause.revision;
        speech.cause = Some(outcome.id);
        speech.value = FactValue::ContentEvent {
            definition: content(),
            subjects: vec![entity(4), entity(5)],
        };
        let mut recipient = s.entities[0].clone();
        recipient.id = entity(5);
        recipient.identity_revision = label("fixture-recipient-1");
        s.entities.push(recipient);
        s.decisions.push(AcceptedDecision {
            operation: cause.operation,
            revision: cause.revision,
            facts: vec![cause.id, outcome.id, speech.id],
            draws: vec![],
            effects: vec![],
            source_policy: label("fixture-policy-1"),
            semantic_output: None,
        });
        s.knowledge.push(KnowledgeGrant {
            observer: member(3),
            fact: outcome.id,
            source: cause.id,
        });
        s.beliefs.push(AttributedClaim {
            id: RecordId::from_bytes(&[72; 16]).unwrap(),
            holder: entity(4),
            subject: entity(4),
            claim: "I gained a resource; none was spent".to_owned(),
            evidence: vec![outcome.id],
            audience: AudienceScope::Members(vec![member(3)]),
            source: content(),
        });
        s.memories.push(MemoryEpisode {
            id: RecordId::from_bytes(&[73; 16]).unwrap(),
            holder: entity(4),
            source_facts: vec![speech.id],
            retained_text: "I remember sending the rumor".to_owned(),
            audience: AudienceScope::Members(vec![member(3)]),
            source_revision: revision(1, 5),
        });
        s.continuity.rumors.push(RumorTransmission {
            id: RecordId::from_bytes(&[74; 16]).unwrap(),
            claim: s.beliefs[0].id,
            sender: entity(4),
            recipient: entity(5),
            evidence: vec![speech.id],
            policy: content(),
            remaining_hops: 1,
            audience: AudienceScope::Members(vec![member(3)]),
        });
        s.continuity.summaries.push(MemorySummary {
            id: RecordId::from_bytes(&[75; 16]).unwrap(),
            episodes: vec![s.memories[0].id],
            derived_claims: vec![s.beliefs[0].id],
            source_digest: pins().content.content_digest,
            source_revision: revision(1, 6),
            summarizer: label("fixture-summarizer"),
            model: label("fixture-model"),
            policy: content(),
            audience: AudienceScope::Members(vec![member(3)]),
            text: "The witness recalls an attributed rumor".to_owned(),
            incomplete: false,
        });
        s.facts = vec![cause, outcome, speech];
        s
    }

    #[test]
    fn later_memory_and_summary_preserve_false_belief_and_independent_rumor_event() {
        let original = checkpoint(provenance_state()).unwrap();
        let bytes = encode_checkpoint(&original, codec_limits()).unwrap();
        let restored = decode(&bytes, original.basis(), original.pins()).unwrap();
        assert_eq!(restored, original);
        assert_eq!(encode_checkpoint(&restored, codec_limits()).unwrap(), bytes);
        let state = restored.state();
        let outcome = &state.facts[1];
        let speech = &state.facts[2];
        assert!(matches!(
            &outcome.value,
            FactValue::ResourceChanged {
                before: 5,
                after: 4,
                ..
            }
        ));
        assert!(matches!(&speech.value, FactValue::ContentEvent { .. }));
        assert_eq!(speech.cause, Some(outcome.id));
        assert_eq!(state.knowledge[0].fact, outcome.id);
        assert_eq!(state.knowledge[0].source, state.facts[0].id);
        assert_eq!(state.beliefs[0].evidence, vec![outcome.id]);
        assert_eq!(
            state.beliefs[0].claim,
            "I gained a resource; none was spent"
        );
        assert_eq!(state.memories[0].source_facts, vec![speech.id]);
        assert!(state.memories[0].source_revision > speech.revision);
        assert_eq!(state.continuity.rumors[0].claim, state.beliefs[0].id);
        assert_eq!(state.continuity.rumors[0].evidence, vec![speech.id]);
        assert_ne!(
            state.continuity.rumors[0].evidence,
            state.beliefs[0].evidence
        );
        assert_eq!(state.continuity.rumors[0].sender, entity(4));
        assert_eq!(state.continuity.rumors[0].recipient, entity(5));
        assert_eq!(
            state.continuity.summaries[0].episodes,
            vec![state.memories[0].id]
        );
        assert_eq!(
            state.continuity.summaries[0].derived_claims,
            vec![state.beliefs[0].id]
        );
        assert!(state.continuity.summaries[0].source_revision > state.memories[0].source_revision);
        assert_ne!(state.memories[0].source_facts, state.beliefs[0].evidence);
    }

    #[test]
    fn edits_and_compaction_of_derived_records_leave_canonical_history_intact() {
        let original = checkpoint(provenance_state()).unwrap();
        let mut edited = original.state().clone();
        edited.beliefs[0].claim = "I gained two resources".to_owned();
        edited.memories[0].retained_text = "I do not recall the words".to_owned();
        edited.continuity.summaries[0].text = "Uncertain recollection".to_owned();
        edited.continuity.summaries[0].incomplete = true;
        let edited = checkpoint(edited).unwrap();
        let mut compacted = edited.state().clone();
        compacted.knowledge.clear();
        compacted.beliefs.clear();
        compacted.memories.clear();
        compacted.continuity.rumors.clear();
        compacted.continuity.summaries.clear();
        let compacted = checkpoint(compacted).unwrap();
        for candidate in [&edited, &compacted] {
            assert_eq!(candidate.state().facts, original.state().facts);
            assert_eq!(candidate.state().decisions, original.state().decisions);
            assert_eq!(candidate.state().resources, original.state().resources);
            assert_eq!(candidate.basis(), original.basis());
            assert_eq!(candidate.pins(), original.pins());
        }
    }

    #[test]
    fn missing_and_ambiguous_source_ids_refuse_without_partial_checkpoint() {
        let original = checkpoint(provenance_state()).unwrap();
        let retained = original.clone();
        for case in [
            "missing-memory-fact",
            "missing-summary-episode",
            "missing-summary-claim",
            "missing-rumor-claim",
            "duplicate-memory-id",
        ] {
            let mut candidate = original.state().clone();
            match case {
                "missing-memory-fact" => {
                    candidate.memories[0].source_facts[0] = FactId::from_bytes(&[99; 16]).unwrap()
                }
                "missing-summary-episode" => {
                    candidate.continuity.summaries[0].episodes[0] =
                        RecordId::from_bytes(&[99; 16]).unwrap()
                }
                "missing-summary-claim" => {
                    candidate.continuity.summaries[0].derived_claims[0] =
                        RecordId::from_bytes(&[99; 16]).unwrap()
                }
                "missing-rumor-claim" => {
                    candidate.continuity.rumors[0].claim = RecordId::from_bytes(&[99; 16]).unwrap()
                }
                "duplicate-memory-id" => candidate.memories.push(candidate.memories[0].clone()),
                _ => unreachable!(),
            }
            let expected = if case == "duplicate-memory-id" {
                CheckpointError::DuplicateIdentity
            } else {
                CheckpointError::InvalidReference
            };
            assert_eq!(checkpoint(candidate), Err(expected), "{case}");
            assert_eq!(original, retained, "{case}");
        }
    }

    #[test]
    fn recovery_requires_exact_admitted_source_pins() {
        let original = checkpoint(provenance_state()).unwrap();
        let bytes = encode_checkpoint(&original, codec_limits()).unwrap();
        let mut wrong = pins();
        wrong.content.content_digest = ContentDigest([99; 32]);
        assert_eq!(
            decode(&bytes, basis(), &wrong),
            Err(CodecError::Checkpoint(CheckpointError::ContentMismatch))
        );
        assert_eq!(decode(&bytes, basis(), original.pins()).unwrap(), original);
    }
}

mod narrative_history_d01_source_contract {
    use super::*;

    fn record(value: u8) -> RecordId {
        RecordId::from_bytes(&[value; 16]).unwrap()
    }

    fn accepted_structural_state() -> GameState {
        let mut supplied = state();
        let cause = fact(71, 0);
        supplied.facts.push(cause.clone());
        supplied.decisions.push(AcceptedDecision {
            operation: cause.operation,
            revision: cause.revision,
            facts: vec![cause.id],
            draws: vec![],
            effects: vec![],
            source_policy: label("fixture-structural-policy-1"),
            semantic_output: None,
        });
        supplied.narrative.completed_beats.push(content());
        supplied.narrative.open_threads.push(content());
        supplied.narrative.accepted_facts.push(cause.id);
        supplied.continuity.hooks.push(CharacterHook {
            id: record(72),
            member: member(3),
            definition: content(),
            source_facts: vec![cause.id],
            consent_generation: 1,
            audience: AudienceScope::Members(vec![member(3)]),
        });
        supplied.continuity.arcs.push(StoryArc {
            id: record(73),
            definition: content(),
            phase: content(),
            source_facts: vec![cause.id],
            active_hooks: vec![record(72)],
        });
        supplied.threats.push(ThreatClock {
            id: record(74),
            definition: content(),
            progress: 2,
            capacity: 5,
        });
        supplied
    }

    #[test]
    fn accepted_structural_records_survive_native_checkpoint_round_trip() {
        let current = checkpoint(accepted_structural_state()).unwrap();
        let bytes = encode_checkpoint(&current, codec_limits()).unwrap();
        let restored = decode(&bytes, current.basis(), current.pins()).unwrap();

        assert_eq!(restored, current);
        assert_eq!(restored.state().narrative.completed_beats, vec![content()]);
        assert_eq!(restored.state().narrative.open_threads, vec![content()]);
        let cause = &restored.state().facts[0];
        assert_eq!(restored.state().narrative.accepted_facts, vec![cause.id]);
        assert_eq!(restored.state().decisions[0].facts, vec![cause.id]);
        assert_eq!(
            restored.state().continuity.hooks[0].source_facts,
            vec![cause.id]
        );
        assert_eq!(
            restored.state().continuity.arcs[0].source_facts,
            vec![cause.id]
        );
        assert_eq!(
            restored.state().continuity.arcs[0].active_hooks,
            vec![record(72)]
        );
        assert_eq!(
            restored.state().continuity.hooks[0].audience,
            AudienceScope::Members(vec![member(3)])
        );
        assert_eq!(restored.state().threats[0].definition, content());
        assert_eq!(restored.state().threats[0].progress, 2);
        assert_eq!(restored.state().threats[0].capacity, 5);
        assert_eq!(restored.pins(), &pins());
    }

    #[test]
    fn foreign_content_and_missing_cause_or_hook_refuse_complete_candidate() {
        let original = checkpoint(accepted_structural_state()).unwrap();
        let mut foreign = original.state().clone();
        foreign.continuity.hooks[0].definition.package = label("foreign-package-1");
        assert_eq!(checkpoint(foreign), Err(CheckpointError::InvalidReference));

        let mut missing_cause = original.state().clone();
        missing_cause.continuity.arcs[0].source_facts[0] = FactId::from_bytes(&[99; 16]).unwrap();
        assert_eq!(
            checkpoint(missing_cause),
            Err(CheckpointError::InvalidReference)
        );

        let mut missing_hook = original.state().clone();
        missing_hook.continuity.arcs[0].active_hooks[0] = record(98);
        assert_eq!(
            checkpoint(missing_hook),
            Err(CheckpointError::InvalidReference)
        );
        assert_eq!(original.state(), &accepted_structural_state());
    }

    #[test]
    fn replay_refuses_stale_or_foreign_checkpoint_pins() {
        let current = checkpoint(accepted_structural_state()).unwrap();
        let bytes = encode_checkpoint(&current, codec_limits()).unwrap();
        let mut old_basis = current.basis();
        old_basis.revision = revision(2, 7);
        assert_eq!(
            decode(&bytes, old_basis, current.pins()),
            Err(CodecError::Checkpoint(CheckpointError::StaleBasis))
        );

        let mut foreign_pins = current.pins().clone();
        foreign_pins.content.package_digest = ContentDigest([99; 32]);
        assert_eq!(
            decode(&bytes, current.basis(), &foreign_pins),
            Err(CodecError::Checkpoint(CheckpointError::ContentMismatch))
        );
    }

    #[test]
    fn oversized_codec_and_invalid_threat_value_refuse_without_mutating_current() {
        let current = checkpoint(accepted_structural_state()).unwrap();
        let mut invalid_threat = current.state().clone();
        invalid_threat.threats[0].progress = 6;
        assert_eq!(
            checkpoint(invalid_threat),
            Err(CheckpointError::InvalidResource)
        );

        let mut zero_capacity = current.state().clone();
        zero_capacity.threats[0].capacity = 0;
        assert_eq!(
            checkpoint(zero_capacity),
            Err(CheckpointError::InvalidResource)
        );

        let mut oversized = codec_limits();
        oversized.maximum_document_bytes = 1;
        assert_eq!(
            encode_checkpoint(&current, oversized),
            Err(CodecError::Capacity)
        );
        assert_eq!(current.state(), &accepted_structural_state());
    }
}
