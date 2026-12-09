use std::collections::HashSet;

use serde_json::{Value, json};

use df_types::{CampaignId, MemberId, OperationId, SessionId, TenantId};

use super::callback::{
    AppliedState, ControlAuthCause, ControlAuthError, ControlNonceCache, ControlRequest,
    DrainIntent, DrainOrder, HeartbeatAnswer, HeartbeatReport, LinkState, PortalCall, Presence,
    SealedAnswer,
};
use super::descriptor::{
    AdventureRef, CreditSignal, DESCRIPTOR_VERSION, DescriptorCause, DescriptorError,
    DescriptorLimits, ExpectedPlacement, GrantState, HeadSession, MAXIMUM_FRAME_BYTES,
    MAXIMUM_PROVIDER_BYTES, MembershipSnapshot, ProviderCapability, ProviderChoice, ProviderGrant,
    ProviderKey, SafetyProfile, SessionPhase, StartDescriptor,
};
use super::status::{EndCause, PauseCause, RunState, StartExit, StartPhase, StatusReport};
use super::token::{
    ControlKey, IssueCause, KeyRoot, LinkKey, LinkRole, LinkToken, SpentNonces, TokenCause,
    TokenClaims, TokenError, TokenExpectation, TokenNonce,
};
use super::{PlacementId, SecretBuffer, SecretText, WireId, WireIdentity};
use crate::clock::{FakeClock, FakeMonotonicClock};
use crate::secrets::hex;

const NOW_MS: u64 = 1_800_000_000_000;
const NOW_S: u64 = NOW_MS / 1_000;

fn id16(seed: u8) -> [u8; 16] {
    [seed; 16]
}

fn session(seed: u8) -> SessionId {
    SessionId::from_bytes(&id16(seed)).unwrap()
}

fn member(seed: u8) -> MemberId {
    MemberId::from_bytes(&id16(seed)).unwrap()
}

fn placement(seed: u8) -> PlacementId {
    PlacementId::from_bytes(&id16(seed)).unwrap()
}

fn root(seed: u8) -> KeyRoot {
    KeyRoot::from_bytes([seed; 32])
}

fn nonce(seed: u8) -> TokenNonce {
    TokenNonce::from_bytes([seed; 16])
}

struct Spent(HashSet<[u8; 16]>);

impl Spent {
    fn none() -> Self {
        Self(HashSet::new())
    }
}

impl SpentNonces for Spent {
    fn is_spent(&self, nonce: &TokenNonce) -> bool {
        self.0.contains(nonce.as_bytes())
    }
}

fn claims(role: LinkRole) -> TokenClaims {
    TokenClaims {
        role,
        session: session(1),
        link_generation: 3,
        epoch: if role == LinkRole::Join { 7 } else { 0 },
        expires_s: NOW_S + 60,
        nonce: nonce(9),
        member: (role == LinkRole::Seat).then(|| member(4)),
    }
}

fn expectation(role: LinkRole) -> TokenExpectation {
    TokenExpectation {
        session: session(1),
        link_generation: 3,
        join_epoch: 7,
        role,
    }
}

fn link_key() -> LinkKey {
    root(1).link_key(&session(1), 3)
}

fn refusal(result: Result<TokenClaims, TokenError>) -> TokenCause {
    result.unwrap_err().cause
}

fn verify(token: &str, role: LinkRole, clock: &FakeClock) -> Result<TokenClaims, TokenError> {
    link_key().verify(token, &expectation(role), clock, &Spent::none())
}

// Token

#[test]
fn every_role_round_trips_on_a_controlled_clock() {
    let clock = FakeClock::at(NOW_MS);
    for role in LinkRole::ALL {
        let token = link_key().mint(&claims(role)).unwrap();
        assert!(token.as_str().starts_with(&format!("v1.{}.", role.key())));
        assert_eq!(verify(token.as_str(), role, &clock).unwrap(), claims(role));
    }
}

#[test]
fn a_token_is_good_until_its_expiry_second_and_not_at_it() {
    let clock = FakeClock::at(NOW_MS);
    let token = link_key().mint(&claims(LinkRole::Display)).unwrap();
    clock.set_ms((NOW_S + 59) * 1_000 + 999);
    assert!(verify(token.as_str(), LinkRole::Display, &clock).is_ok());
    clock.set_ms((NOW_S + 60) * 1_000);
    assert_eq!(
        refusal(verify(token.as_str(), LinkRole::Display, &clock)),
        TokenCause::Expired
    );
}

#[test]
fn each_refusal_names_its_cause() {
    let clock = FakeClock::at(NOW_MS);
    let key = link_key();
    let fresh = |claims: &TokenClaims| key.mint(claims).unwrap();

    let other_session = TokenClaims {
        session: session(2),
        ..claims(LinkRole::Display)
    };
    assert_eq!(
        refusal(verify(
            fresh(&other_session).as_str(),
            LinkRole::Display,
            &clock
        )),
        TokenCause::WrongSession
    );
    let other_generation = TokenClaims {
        link_generation: 2,
        ..claims(LinkRole::Display)
    };
    assert_eq!(
        refusal(verify(
            fresh(&other_generation).as_str(),
            LinkRole::Display,
            &clock
        )),
        TokenCause::WrongGeneration
    );
    assert_eq!(
        refusal(verify(
            fresh(&claims(LinkRole::Join)).as_str(),
            LinkRole::Display,
            &clock
        )),
        TokenCause::WrongRole
    );
    let old_epoch = TokenClaims {
        epoch: 6,
        ..claims(LinkRole::Join)
    };
    assert_eq!(
        refusal(verify(fresh(&old_epoch).as_str(), LinkRole::Join, &clock)),
        TokenCause::StaleJoinEpoch
    );
    let spent = Spent(HashSet::from([*nonce(9).as_bytes()]));
    let token = fresh(&claims(LinkRole::Probe));
    assert_eq!(
        refusal(key.verify(
            token.as_str(),
            &expectation(LinkRole::Probe),
            &clock,
            &spent
        )),
        TokenCause::Spent
    );
}

#[test]
fn a_new_join_epoch_leaves_the_tv_and_seated_phones_alone() {
    let clock = FakeClock::at(NOW_MS);
    let key = link_key();
    let display = key.mint(&claims(LinkRole::Display)).unwrap();
    let seat = key.mint(&claims(LinkRole::Seat)).unwrap();
    let join = key.mint(&claims(LinkRole::Join)).unwrap();
    let rotated = |role| TokenExpectation {
        join_epoch: 8,
        ..expectation(role)
    };
    let check = |token: &LinkToken, role| {
        key.verify(token.as_str(), &rotated(role), &clock, &Spent::none())
    };
    assert!(check(&display, LinkRole::Display).is_ok());
    assert!(check(&seat, LinkRole::Seat).is_ok());
    assert_eq!(
        check(&join, LinkRole::Join).unwrap_err().cause,
        TokenCause::StaleJoinEpoch
    );
}

#[test]
fn the_mac_is_checked_before_anything_the_token_claims() {
    let clock = FakeClock::at(NOW_MS);
    // Wrong session, expired and forged: only the signature failure is reported.
    let forged = TokenClaims {
        session: session(2),
        expires_s: 1,
        ..claims(LinkRole::Display)
    };
    let token = root(2).link_key(&session(2), 3).mint(&forged).unwrap();
    assert_eq!(
        refusal(verify(token.as_str(), LinkRole::Display, &clock)),
        TokenCause::BadMac
    );
}

#[test]
fn changing_any_signed_field_or_the_key_breaks_the_mac() {
    let clock = FakeClock::at(NOW_MS);
    let mutate = |role: LinkRole, index: usize, replacement: &str| {
        let text = link_key().mint(&claims(role)).unwrap().as_str().to_owned();
        let mut fields: Vec<&str> = text.split('.').collect();
        fields[index] = replacement;
        fields.join(".")
    };
    // Every signed field of a seat grant, then the join epoch and the role of other tokens: each
    // mutation is well formed, so the only thing wrong with it is the signature.
    let mutations = [
        (LinkRole::Seat, 2, "02020202020202020202020202020202"),
        (LinkRole::Seat, 3, "4"),
        (LinkRole::Seat, 5, "1800000061"),
        (LinkRole::Seat, 6, "ffffffffffffffffffffffffffffffff"),
        (LinkRole::Seat, 7, "03030303030303030303030303030303"),
        (LinkRole::Join, 4, "8"),
        (LinkRole::Display, 1, "probe"),
    ];
    for (role, index, replacement) in mutations {
        let variant = mutate(role, index, replacement);
        assert_eq!(
            refusal(verify(
                &variant,
                LinkRole::from_key(variant.split('.').nth(1).unwrap()).unwrap(),
                &clock
            )),
            TokenCause::BadMac,
            "{index}: {variant}"
        );
    }
    let text = link_key()
        .mint(&claims(LinkRole::Seat))
        .unwrap()
        .as_str()
        .to_owned();
    let mut flipped = text.clone();
    flipped.pop();
    flipped.push(if text.ends_with('0') { '1' } else { '0' });
    assert_eq!(
        refusal(verify(&flipped, LinkRole::Seat, &clock)),
        TokenCause::BadMac
    );
    let wrong_key = root(1).link_key(&session(1), 4);
    assert_eq!(
        wrong_key
            .verify(&text, &expectation(LinkRole::Seat), &clock, &Spent::none())
            .unwrap_err()
            .cause,
        TokenCause::BadMac
    );
}

#[test]
fn malformed_text_is_refused_without_a_signature_check() {
    let clock = FakeClock::at(NOW_MS);
    let good = link_key()
        .mint(&claims(LinkRole::Display))
        .unwrap()
        .as_str()
        .to_owned();
    let fields: Vec<&str> = good.split('.').collect();
    let with = |index: usize, value: &str| {
        let mut changed = fields.clone();
        changed[index] = value;
        changed.join(".")
    };
    for text in [
        String::new(),
        "v1".to_owned(),
        good.rsplit_once('.').unwrap().0.to_owned(),
        format!("{good}.00"),
        with(1, "root"),
        with(2, "zz"),
        with(3, "03"),
        with(3, "+3"),
        with(4, "1"),
        with(5, "-1"),
        with(6, "abcd"),
        with(7, "04040404040404040404040404040404"),
        with(8, "AB"),
    ] {
        assert_eq!(
            refusal(verify(&text, LinkRole::Display, &clock)),
            TokenCause::Malformed,
            "{text}"
        );
    }
    assert_eq!(
        refusal(verify(
            &good.replacen("v1", "v2", 1),
            LinkRole::Display,
            &clock
        )),
        TokenCause::UnknownVersion
    );
}

#[test]
fn a_seat_grant_needs_its_member_and_no_other_role_has_one() {
    let key = link_key();
    let mint = |claims: TokenClaims| key.mint(&claims).map(|_| ()).unwrap_err().cause;
    assert_eq!(
        mint(TokenClaims {
            member: None,
            ..claims(LinkRole::Seat)
        }),
        IssueCause::MemberMissing
    );
    assert_eq!(
        mint(TokenClaims {
            member: Some(member(4)),
            ..claims(LinkRole::Join)
        }),
        IssueCause::MemberNotAllowed
    );
    assert_eq!(
        mint(TokenClaims {
            epoch: 1,
            ..claims(LinkRole::Display)
        }),
        IssueCause::EpochOnNonJoin
    );
}

#[test]
fn no_debug_output_carries_a_secret() {
    let key = link_key();
    let token = key.mint(&claims(LinkRole::Display)).unwrap();
    let key_hex = hex(key.expose());
    for shown in [
        format!("{key:?}"),
        format!("{token:?}"),
        format!("{:?}", root(1)),
        format!("{:?}", SecretText::new("sk-live".into()).unwrap()),
    ] {
        assert!(shown.contains("redacted"), "{shown}");
        assert!(
            !shown.contains(&key_hex)
                && !shown.contains(token.as_str())
                && !shown.contains("sk-live")
        );
    }
}

// Derived-secret independence

#[test]
fn derived_secrets_are_distinct_deterministic_and_bound_to_their_inputs() {
    let root = root(1);
    let (s, p) = (session(1), placement(1));
    // The same 16 identity bytes and generation feed every derivation; only the label differs.
    let derived: Vec<[u8; 32]> = vec![
        *root.link_key(&s, 3).expose(),
        *root.control_key(&p, 3).expose(),
        *root.edge_token(&p, 3).expose(),
        *root.callback_token(&p, 3).expose(),
        *root.expose(),
    ];
    let distinct: HashSet<[u8; 32]> = derived.iter().copied().collect();
    assert_eq!(distinct.len(), derived.len());
    assert_eq!(root.link_key(&s, 3), root.link_key(&s, 3));
    assert_ne!(root.link_key(&s, 3), root.link_key(&s, 4));
    assert_ne!(root.link_key(&s, 3), root.link_key(&session(2), 3));
    assert_ne!(root.control_key(&p, 3), root.control_key(&p, 4));
    assert_ne!(root.control_key(&p, 3), root.control_key(&placement(2), 3));
    assert_ne!(root.link_key(&s, 3), self::root(2).link_key(&s, 3));
    // A token signed under one key is not a MAC under another derived key.
    let clock = FakeClock::at(NOW_MS);
    let token = root
        .link_key(&s, 3)
        .mint(&claims(LinkRole::Display))
        .unwrap();
    let as_control = LinkKey::from_bytes(*root.control_key(&p, 3).expose());
    assert_eq!(
        as_control
            .verify(
                token.as_str(),
                &expectation(LinkRole::Display),
                &clock,
                &Spent::none()
            )
            .unwrap_err()
            .cause,
        TokenCause::BadMac
    );
}

// Start exits and status

#[test]
fn start_exits_use_codes_64_to_74_in_the_documented_order() {
    let expected = [
        (StartExit::DescriptorRejected, 64),
        (StartExit::ProviderKeyMissing, 65),
        (StartExit::NoEngine, 66),
        (StartExit::StoreLocked, 67),
        (StartExit::BindFailed, 68),
        (StartExit::StoreFault, 69),
        (StartExit::FenceLost, 70),
        (StartExit::NoAdventure, 71),
        (StartExit::PackInvalid, 72),
        (StartExit::StoreUnavailable, 73),
        (StartExit::CustodyRefused, 74),
    ];
    assert_eq!(expected.len(), StartExit::ALL.len());
    for (exit, code) in expected {
        assert_eq!(exit.code(), code);
        assert_eq!(StartExit::from_code(i32::from(code)), Some(exit));
        assert_eq!(serde_json::to_value(exit).unwrap(), json!(exit.key()));
        assert_eq!(StartExit::from_key(exit.key()), Some(exit));
    }
    for other in [0, 1, 63, 75, 137, -1] {
        assert_eq!(StartExit::from_code(other), None);
    }
}

fn status_json() -> Value {
    json!({
        "placement_id": hex(&id16(5)), "generation": 2, "session": hex(&id16(1)),
        "campaign": hex(&id16(6)), "revision": "r1", "assets_digest": "a", "catalog_digest": "c",
        "invocation_id": "i", "engine": true,
        "run": {"state": "active", "paused_causes": ["credit", "tv_lost"]},
        "fault": null, "start_phase": "active", "links_generation": 3, "members_revision": 4,
        "room_code": "ABCD"
    })
}

#[test]
fn a_status_report_round_trips_and_refuses_unknown_fields() {
    let report: StatusReport = serde_json::from_value(status_json()).unwrap();
    assert_eq!(
        report.run,
        RunState::Active {
            paused_causes: vec![PauseCause::Credit, PauseCause::TvLost]
        }
    );
    assert_eq!(serde_json::to_value(&report).unwrap(), status_json());
    let mut extra = status_json();
    extra["surprise"] = json!(1);
    assert!(serde_json::from_value::<StatusReport>(extra).is_err());
    let mut nested = status_json();
    nested["run"]["surprise"] = json!(1);
    assert!(serde_json::from_value::<StatusReport>(nested).is_err());
    let ended: RunState = serde_json::from_value(json!({
        "state": "ended", "session": hex(&id16(1)), "run_generation": 1,
        "kind": "start_aborted", "cause": "faulted"
    }))
    .unwrap();
    // A Start that was aborted leaves the session open: it is neither ready nor an end.
    assert!(!ended.is_ready_for(SessionPhase::Ended));
    assert!(!ended.matches_terminal(SessionPhase::Ended));
    for kind in ["end", "abandoned"] {
        let real_end: RunState = serde_json::from_value(json!({
            "state": "ended", "session": hex(&id16(1)), "run_generation": 1,
            "kind": kind, "cause": "completed"
        }))
        .unwrap();
        // A booted Ended head is never ready, for any phase (A13); it only reconciles an end.
        for phase in [
            SessionPhase::Lobby,
            SessionPhase::Preparing,
            SessionPhase::Active,
            SessionPhase::Ended,
        ] {
            assert!(!real_end.is_ready_for(phase), "{kind} {phase:?}");
        }
        assert!(real_end.matches_terminal(SessionPhase::Ended));
        assert!(!real_end.matches_terminal(SessionPhase::Active));
    }
    assert!(!RunState::AwaitingClaim {}.is_ready_for(SessionPhase::Lobby));
    assert!(!RunState::AwaitingClaim {}.matches_terminal(SessionPhase::Ended));
    assert!(RunState::Lobby { open: true }.is_ready_for(SessionPhase::Lobby));
    assert!(!RunState::Lobby { open: true }.matches_terminal(SessionPhase::Lobby));
    assert!(!RunState::Preparing {}.is_ready_for(SessionPhase::Active));
    assert!(RunState::Preparing {}.is_ready_for(SessionPhase::Preparing));
    assert!(
        RunState::Active {
            paused_causes: vec![]
        }
        .is_ready_for(SessionPhase::Active)
    );
}

#[test]
fn every_tagged_variant_refuses_unexpected_fields() {
    let id = hex(&id16(8));
    let states = [
        json!({"state": "awaiting_claim"}),
        json!({"state": "lobby", "open": true}),
        json!({"state": "preparing"}),
        json!({"state": "active", "paused_causes": []}),
        json!({"state": "ended", "session": hex(&id16(1)), "run_generation": 1,
            "kind": "end", "cause": "completed"}),
    ];
    for state in states {
        assert!(
            serde_json::from_value::<RunState>(state.clone()).is_ok(),
            "{state}"
        );
        let mut extra = state.clone();
        extra["extra"] = json!(1);
        assert!(
            serde_json::from_value::<RunState>(extra).is_err(),
            "{state}"
        );
    }
    let grants = [
        json!({"state": "none"}),
        json!({"state": "granted", "id": id}),
        json!({"state": "activated", "id": id}),
        json!({"state": "aborted", "id": id}),
    ];
    for grant in grants {
        assert!(
            serde_json::from_value::<GrantState>(grant.clone()).is_ok(),
            "{grant}"
        );
        let mut extra = grant.clone();
        extra["extra"] = json!(1);
        assert!(
            serde_json::from_value::<GrantState>(extra).is_err(),
            "{grant}"
        );
    }
    assert_eq!(
        serde_json::to_value(RunState::Preparing {}).unwrap(),
        json!({"state": "preparing"})
    );
    assert_eq!(
        serde_json::to_value(GrantState::None {}).unwrap(),
        json!({"state": "none"})
    );
}

// Descriptor

fn expected() -> ExpectedPlacement {
    ExpectedPlacement {
        placement_id: placement(5),
        generation: 2,
    }
}

fn descriptor() -> StartDescriptor {
    let root = root(1);
    StartDescriptor {
        version: DESCRIPTOR_VERSION,
        placement_id: WireId(placement(5)),
        generation: 2,
        placer_epoch: 11,
        session: WireId(session(1)),
        campaign: WireId(CampaignId::from_bytes(&id16(6)).unwrap()),
        tenant: WireId(TenantId::from_bytes(&id16(7)).unwrap()),
        session_phase: SessionPhase::Lobby,
        adventure: AdventureRef {
            catalog_id: "ember-vault".into(),
            content_revision: "rev-9".into(),
        },
        grant: GrantState::Granted {
            id: WireId(OperationId::from_bytes(&id16(8)).unwrap()),
        },
        head_session: Some(HeadSession {
            session: WireId(session(3)),
            phase: SessionPhase::Active,
            cause: Some(EndCause::Abandoned),
        }),
        host_member: WireId(member(4)),
        max_seats: 5,
        public_origin: "https://0101.tables.example".into(),
        link_key: root.link_key(&session(1), 3),
        link_generation: 3,
        join_epoch: 7,
        control_key: root.control_key(&placement(5), 2),
        edge_token: root.edge_token(&placement(5), 2),
        callback_token: root.callback_token(&placement(5), 2),
        members: MembershipSnapshot {
            revision: 4,
            members: vec![WireId(member(4)), WireId(member(2))],
        },
        credit: CreditSignal::Ok,
        safety: SafetyProfile {
            revision: 1,
            lines: vec!["spiders".into()],
            veils: vec![],
        },
        providers: ProviderGrant {
            selection: vec![ProviderChoice {
                capability: ProviderCapability::Text,
                provider: "acme".into(),
                model: "m1".into(),
            }],
            keys: vec![ProviderKey {
                provider: "acme".into(),
                key: SecretText::new("sk-canary-123".into()).unwrap(),
            }],
        },
        limits: DescriptorLimits {
            max_pending_admissions: 12,
            member_lease_ms: 120_000,
            claim_retry_window_ms: 20_000,
            heartbeat_interval_ms: 15_000,
            lease_safety_margin_ms: 30_000,
        },
        trace_parent: Some("00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".into()),
    }
}

fn frame_json() -> Value {
    serde_json::from_slice(descriptor().to_frame().unwrap().as_bytes()).unwrap()
}

fn refused(frame: &[u8]) -> DescriptorCause {
    StartDescriptor::from_frame(frame, &expected())
        .unwrap_err()
        .cause
}

#[test]
fn a_descriptor_frame_round_trips_through_stdin_bytes() {
    let frame = descriptor().to_frame().unwrap();
    let read = StartDescriptor::from_frame(frame.as_bytes(), &expected()).unwrap();
    assert!(read == descriptor());
    assert_eq!(read.link_key, descriptor().link_key);
}

#[test]
fn a_descriptor_refuses_unknown_fields_at_every_level() {
    let paths: [&[&str]; 8] = [
        &[],
        &["adventure"],
        &["grant"],
        &["head_session"],
        &["members"],
        &["safety"],
        &["providers", "keys", "0"],
        &["limits"],
    ];
    for path in paths {
        let mut value = frame_json();
        let mut at = &mut value;
        for step in path {
            at = if let Ok(index) = step.parse::<usize>() {
                &mut at[index]
            } else {
                &mut at[*step]
            };
        }
        at["unexpected"] = json!(true);
        let cause = refused(&serde_json::to_vec(&value).unwrap());
        assert_eq!(cause, DescriptorCause::Malformed, "{path:?}");
    }
    let mut missing = frame_json();
    missing.as_object_mut().unwrap().remove("control_key");
    assert_eq!(
        refused(&serde_json::to_vec(&missing).unwrap()),
        DescriptorCause::Malformed
    );
}

#[test]
fn a_descriptor_is_refused_for_size_version_placement_and_shape() {
    assert_eq!(
        refused(&vec![b' '; MAXIMUM_FRAME_BYTES + 1]),
        DescriptorCause::TooLarge
    );
    assert_eq!(refused(b"not json"), DescriptorCause::Malformed);
    let change = |edit: &dyn Fn(&mut Value)| {
        let mut value = frame_json();
        edit(&mut value);
        refused(&serde_json::to_vec(&value).unwrap())
    };
    assert_eq!(
        change(&|v| v["version"] = json!(2)),
        DescriptorCause::UnsupportedVersion
    );
    assert_eq!(
        change(&|v| v["generation"] = json!(3)),
        DescriptorCause::PlacementMismatch
    );
    assert_eq!(
        change(&|v| v["placement_id"] = json!(hex(&id16(6)))),
        DescriptorCause::PlacementMismatch
    );
    assert_eq!(
        change(&|v| v["placement_id"] = json!("0".repeat(32))),
        DescriptorCause::Malformed
    );
    assert_eq!(
        change(&|v| v["public_origin"] = json!("https://a.example/path")),
        DescriptorCause::InvalidOrigin
    );
    assert_eq!(
        change(&|v| v["public_origin"] = json!("a.example")),
        DescriptorCause::InvalidOrigin
    );
    assert_eq!(
        change(&|v| v["max_seats"] = json!(0)),
        DescriptorCause::NoSeats
    );
    assert_eq!(
        change(&|v| v["trace_parent"] = json!("x".repeat(129))),
        DescriptorCause::InvalidTraceParent
    );
    assert_eq!(
        change(&|v| v["link_key"] = json!("abc")),
        DescriptorCause::Malformed
    );
    assert_eq!(
        change(&|v| v["session_phase"] = json!("started")),
        DescriptorCause::Malformed
    );
    assert_eq!(
        change(&|v| v["providers"]["keys"] = json!([])),
        DescriptorCause::ProviderKeyMissing
    );
    assert_eq!(
        change(&|v| v["providers"]["keys"][0]["key"] = json!("k".repeat(MAXIMUM_PROVIDER_BYTES))),
        DescriptorCause::ProvidersTooLarge
    );
}

#[test]
fn a_refused_descriptor_maps_to_its_start_exit_and_says_nothing_of_the_frame() {
    let mut value = frame_json();
    value["providers"]["keys"] = json!([]);
    let error =
        StartDescriptor::from_frame(&serde_json::to_vec(&value).unwrap(), &expected()).unwrap_err();
    assert_eq!(error.exit(), StartExit::ProviderKeyMissing);
    let rejected =
        StartDescriptor::from_frame(b"{\"version\":\"sk-canary-123\"}", &expected()).unwrap_err();
    assert_eq!(rejected.exit(), StartExit::DescriptorRejected);
    assert!(!format!("{rejected} {rejected:?}").contains("canary"));
}

#[test]
fn a_descriptor_to_be_written_is_checked_like_one_read() {
    let mut big = descriptor();
    big.safety.lines = vec!["x".repeat(1_000); 70];
    assert_eq!(big.to_frame().unwrap_err().cause, DescriptorCause::TooLarge);
    let mut keyless = descriptor();
    keyless.providers.keys.clear();
    assert_eq!(
        keyless.to_frame().unwrap_err().exit(),
        StartExit::ProviderKeyMissing
    );
}

#[test]
fn a_descriptor_debug_prints_field_names_only() {
    let shown = format!("{:?}", descriptor());
    for name in [
        "link_key",
        "control_key",
        "edge_token",
        "callback_token",
        "providers",
        "trace_parent",
    ] {
        assert!(shown.contains(name), "{name}");
    }
    for secret in [
        "canary",
        "ember-vault",
        &hex(descriptor().link_key.expose()),
        &hex(descriptor().edge_token.expose()),
        "tables.example",
    ] {
        assert!(!shown.contains(secret), "{secret}");
    }
    let keys = format!("{:?}", descriptor().providers);
    assert!(!keys.contains("canary"));
}

// Control HMAC

fn control_key() -> ControlKey {
    root(1).control_key(&placement(5), 2)
}

fn request<'a>() -> ControlRequest<'a> {
    ControlRequest {
        method: "POST",
        path: "/control/revoke",
        body: b"{\"revision\":2}",
    }
}

fn control_failure(result: Result<(), ControlAuthError>) -> ControlAuthCause {
    result.unwrap_err().cause
}

#[test]
fn a_signed_control_request_verifies_once() {
    let clock = FakeClock::at(NOW_MS);
    let mut cache = ControlNonceCache::default();
    let header = control_key().sign_request(&request(), NOW_S, &nonce(1));
    assert!(
        header
            .as_header_value()
            .starts_with(&format!("HMAC {NOW_S}."))
    );
    assert!(
        control_key()
            .verify_request(header.as_header_value(), &request(), &clock, &mut cache)
            .is_ok()
    );
    assert_eq!(
        control_failure(control_key().verify_request(
            header.as_header_value(),
            &request(),
            &clock,
            &mut cache
        )),
        ControlAuthCause::Replayed
    );
    assert!(!format!("{header:?}").contains(&hex(nonce(1).as_bytes())));
}

#[test]
fn the_mac_covers_method_path_body_time_and_nonce() {
    let clock = FakeClock::at(NOW_MS);
    let key = control_key();
    let header = key.sign_request(&request(), NOW_S, &nonce(1));
    let check = |request: &ControlRequest<'_>, header: &str, key: &ControlKey| {
        control_failure(key.verify_request(
            header,
            request,
            &clock,
            &mut ControlNonceCache::default(),
        ))
    };
    for changed in [
        ControlRequest {
            method: "GET",
            ..request()
        },
        ControlRequest {
            path: "/control/status",
            ..request()
        },
        ControlRequest {
            body: b"{\"revision\":3}",
            ..request()
        },
    ] {
        assert_eq!(
            check(&changed, header.as_header_value(), &key),
            ControlAuthCause::BadMac
        );
    }
    let (_, rest) = header.as_header_value().split_once(' ').unwrap();
    let mut parts: Vec<&str> = rest.split('.').collect();
    let later = (NOW_S + 1).to_string();
    parts[0] = &later;
    assert_eq!(
        check(&request(), &format!("HMAC {}", parts.join(".")), &key),
        ControlAuthCause::BadMac
    );
    let swapped = hex(nonce(2).as_bytes());
    let original_ts = NOW_S.to_string();
    parts[0] = &original_ts;
    parts[1] = &swapped;
    assert_eq!(
        check(&request(), &format!("HMAC {}", parts.join(".")), &key),
        ControlAuthCause::BadMac
    );
    assert_eq!(
        check(
            &request(),
            header.as_header_value(),
            &root(2).control_key(&placement(5), 2)
        ),
        ControlAuthCause::BadMac
    );
    // A path/body split cannot be shifted: the separator and the body digest keep them apart.
    let shifted = ControlRequest {
        method: "POST",
        path: "/control/revoke\0",
        body: b"",
    };
    let moved = key.sign_request(&shifted, NOW_S, &nonce(1));
    assert_ne!(moved.as_header_value(), header.as_header_value());
}

#[test]
fn skew_is_thirty_seconds_either_way() {
    let key = control_key();
    let clock = FakeClock::at(NOW_MS);
    let at = |ts: u64| {
        let header = key.sign_request(&request(), ts, &nonce(1));
        key.verify_request(
            header.as_header_value(),
            &request(),
            &clock,
            &mut ControlNonceCache::default(),
        )
    };
    assert!(at(NOW_S - 30).is_ok());
    assert!(at(NOW_S + 30).is_ok());
    assert_eq!(control_failure(at(NOW_S - 31)), ControlAuthCause::Skewed);
    assert_eq!(control_failure(at(NOW_S + 31)), ControlAuthCause::Skewed);
}

fn cache_of(capacity: usize) -> (ControlNonceCache, FakeMonotonicClock) {
    let mono = FakeMonotonicClock::new();
    (
        ControlNonceCache::new(capacity, Box::new(mono.clone())),
        mono,
    )
}

#[test]
fn the_nonce_cache_is_bounded() {
    let key = control_key();
    let clock = FakeClock::at(NOW_MS);
    let (mut cache, _) = cache_of(2);
    let mut admit = |seed: u8| {
        let header = key.sign_request(&request(), NOW_S, &nonce(seed));
        key.verify_request(header.as_header_value(), &request(), &clock, &mut cache)
    };
    assert!(admit(1).is_ok());
    assert!(admit(2).is_ok());
    assert_eq!(control_failure(admit(3)), ControlAuthCause::CacheFull);
    assert_eq!(control_failure(admit(1)), ControlAuthCause::Replayed);
}

#[test]
fn a_forged_request_never_occupies_a_cache_slot() {
    let key = control_key();
    let clock = FakeClock::at(NOW_MS);
    let (mut cache, _) = cache_of(1);
    let mut forged = key
        .sign_request(&request(), NOW_S, &nonce(4))
        .as_header_value()
        .to_owned();
    forged.pop();
    forged.push(if forged.ends_with('0') { '1' } else { '0' });
    for _ in 0..3 {
        assert_eq!(
            control_failure(key.verify_request(&forged, &request(), &clock, &mut cache)),
            ControlAuthCause::BadMac
        );
    }
    let honest = key.sign_request(&request(), NOW_S, &nonce(5));
    assert!(
        key.verify_request(honest.as_header_value(), &request(), &clock, &mut cache)
            .is_ok()
    );
}

#[test]
fn the_nonce_cache_forgets_as_monotonic_time_passes() {
    let key = control_key();
    let clock = FakeClock::at(NOW_MS);
    let (mut cache, mono) = cache_of(1);
    let first = key.sign_request(&request(), NOW_S, &nonce(1));
    assert!(
        key.verify_request(first.as_header_value(), &request(), &clock, &mut cache)
            .is_ok()
    );
    // Capacity one: a second request fits only once the first has left the window.
    let second = |ts: u64| key.sign_request(&request(), ts, &nonce(2));
    assert_eq!(
        control_failure(key.verify_request(
            second(NOW_S).as_header_value(),
            &request(),
            &clock,
            &mut cache
        )),
        ControlAuthCause::CacheFull
    );
    mono.advance_ms(31_000);
    clock.set_ms((NOW_S + 31) * 1_000);
    assert!(
        key.verify_request(
            second(NOW_S + 31).as_header_value(),
            &request(),
            &clock,
            &mut cache
        )
        .is_ok()
    );
}

#[test]
fn a_request_signed_ahead_never_makes_a_fresh_one_stale() {
    let key = control_key();
    let clock = FakeClock::at(NOW_MS);
    let (mut cache, _) = cache_of(8);
    let mut admit = |seed: u8, ts: u64| {
        let header = key.sign_request(&request(), ts, &nonce(seed));
        key.verify_request(header.as_header_value(), &request(), &clock, &mut cache)
    };
    // Both are inside the 30 s skew of the receiver's clock at NOW_S.
    assert!(admit(1, NOW_S + 30).is_ok());
    assert!(admit(2, NOW_S - 1).is_ok());
    assert!(admit(3, NOW_S - 30).is_ok());
    assert_eq!(
        control_failure(admit(1, NOW_S + 30)),
        ControlAuthCause::Replayed
    );
    assert_eq!(
        control_failure(admit(4, NOW_S - 31)),
        ControlAuthCause::Skewed
    );
}

#[test]
fn a_request_ages_out_of_the_cache_with_monotonic_time() {
    let key = control_key();
    let clock = FakeClock::at(NOW_MS);
    // Capacity one: the second request below is admitted only if the first was evicted.
    let (mut cache, mono) = cache_of(1);
    let original = key.sign_request(&request(), NOW_S, &nonce(1));
    assert!(
        key.verify_request(original.as_header_value(), &request(), &clock, &mut cache)
            .is_ok()
    );
    assert_eq!(
        control_failure(key.verify_request(
            original.as_header_value(),
            &request(),
            &clock,
            &mut cache
        )),
        ControlAuthCause::Replayed
    );
    // Sixty-one real seconds pass and a later request is admitted: that evicts the original.
    mono.advance_ms(61_000);
    clock.set_ms((NOW_S + 61) * 1_000);
    let later = key.sign_request(&request(), NOW_S + 61, &nonce(2));
    assert!(
        key.verify_request(later.as_header_value(), &request(), &clock, &mut cache)
            .is_ok()
    );
}

#[test]
fn traffic_recovers_within_the_skew_window_after_any_step_back() {
    let key = control_key();
    for step_back in [10, 31, 81, 3_600] {
        let clock = FakeClock::at(NOW_MS);
        let (mut cache, mono) = cache_of(64);
        let admit = |cache: &mut ControlNonceCache, seed: u8, ts: u64, clock: &FakeClock| {
            let header = key.sign_request(&request(), ts, &nonce(seed));
            key.verify_request(header.as_header_value(), &request(), clock, cache)
        };
        assert!(admit(&mut cache, 1, NOW_S, &clock).is_ok());
        mono.advance_ms(61_000);
        clock.set_ms((NOW_S + 61) * 1_000);
        assert!(admit(&mut cache, 2, NOW_S + 61, &clock).is_ok());
        // The receiver's clock is corrected back, then both clocks advance by the same time.
        let rolled_back = NOW_S + 61 - step_back;
        clock.set_ms(rolled_back * 1_000);
        mono.advance_ms(120_000);
        clock.set_ms((rolled_back + 120) * 1_000);
        // Fresh requests, signed at the receiver's time and a little behind it, are accepted.
        assert!(
            admit(&mut cache, 3, rolled_back + 120, &clock).is_ok(),
            "{step_back}"
        );
        assert!(
            admit(&mut cache, 4, rolled_back + 119, &clock).is_ok(),
            "{step_back}"
        );
        assert!(
            admit(&mut cache, 5, rolled_back + 100, &clock).is_ok(),
            "{step_back}"
        );
    }
}

#[test]
fn recovery_after_a_step_back_takes_at_most_the_skew_window() {
    let key = control_key();
    let clock = FakeClock::at(NOW_MS);
    let (mut cache, mono) = cache_of(64);
    let admit = |cache: &mut ControlNonceCache, seed: u8, ts: u64, clock: &FakeClock| {
        let header = key.sign_request(&request(), ts, &nonce(seed));
        key.verify_request(header.as_header_value(), &request(), clock, cache)
    };
    assert!(admit(&mut cache, 1, NOW_S, &clock).is_ok());
    clock.set_ms((NOW_S + 61) * 1_000);
    mono.advance_ms(61_000);
    assert!(admit(&mut cache, 2, NOW_S + 61, &clock).is_ok());
    // Step back by 81 s; a request signed a few seconds before the receiver's present second is
    // refused right away, and accepted once that many seconds have passed since the last one.
    clock.set_ms((NOW_S - 20) * 1_000);
    assert_eq!(
        control_failure(admit(&mut cache, 3, NOW_S - 25, &clock)),
        ControlAuthCause::Stale
    );
    for second in 1..=30_u64 {
        mono.advance_ms(1_000);
        clock.set_ms((NOW_S - 20 + second) * 1_000);
        if admit(
            &mut cache,
            100 + second as u8,
            NOW_S - 20 + second - 1,
            &clock,
        )
        .is_ok()
        {
            return;
        }
    }
    panic!("traffic did not recover within the skew window");
}

#[test]
fn malformed_authorizations_are_refused() {
    let clock = FakeClock::at(NOW_MS);
    let key = control_key();
    let good = key
        .sign_request(&request(), NOW_S, &nonce(1))
        .as_header_value()
        .to_owned();
    let (_, rest) = good.split_once(' ').unwrap();
    for header in [
        String::new(),
        "HMAC".into(),
        format!("Bearer {rest}"),
        format!("HMAC {rest}.00"),
        format!("HMAC 0{rest}"),
        format!("HMAC {}", rest.replace('.', ":")),
        format!("HMAC {}", rest.to_uppercase()),
    ] {
        assert_eq!(
            control_failure(key.verify_request(
                &header,
                &request(),
                &clock,
                &mut ControlNonceCache::default()
            )),
            ControlAuthCause::Malformed,
            "{header}"
        );
    }
}

// Heartbeat

fn answer(report_nonce: u8) -> HeartbeatAnswer {
    HeartbeatAnswer {
        nonce: nonce(report_nonce),
        issued_at_ms: NOW_MS,
        fence: Some(12),
        lease_until_ms: Some(NOW_MS + 300_000),
        credit: CreditSignal::Low,
        members: MembershipSnapshot {
            revision: 5,
            members: vec![WireId(member(4))],
        },
        safety: SafetyProfile {
            revision: 2,
            lines: vec![],
            veils: vec!["gore".into()],
        },
        links: LinkState {
            link_generation: 3,
            join_epoch: 7,
            link_key: link_key(),
        },
        join_token: Some(SecretText::new("join-token-text".into()).unwrap()),
        drain: Some(DrainOrder {
            intent_id: WireId(OperationId::from_bytes(&id16(8)).unwrap()),
            intent: DrainIntent::Idle,
        }),
    }
}

#[test]
fn a_sealed_heartbeat_answer_opens_only_for_its_report() {
    let key = control_key();
    let sealed = key.seal_answer(&answer(1)).unwrap();
    assert!(key.open_answer(&nonce(1), &sealed).unwrap() == answer(1));
    let failure = |key: &ControlKey, report: &TokenNonce, sealed: &SealedAnswer| {
        key.open_answer(report, sealed).unwrap_err().cause
    };
    assert_eq!(failure(&key, &nonce(2), &sealed), ControlAuthCause::BadMac);
    assert_eq!(
        failure(&root(2).control_key(&placement(5), 2), &nonce(1), &sealed),
        ControlAuthCause::BadMac
    );
    let json = std::str::from_utf8(sealed.body.as_bytes()).unwrap();
    let tampered = SealedAnswer::from_json(
        &json.replace("\"fence\":12", "\"fence\":13"),
        sealed.mac.clone(),
    );
    assert_eq!(
        failure(&key, &nonce(1), &tampered),
        ControlAuthCause::BadMac
    );
    let short = SealedAnswer::from_json(json, "ab".into());
    assert_eq!(
        failure(&key, &nonce(1), &short),
        ControlAuthCause::Malformed
    );
}

#[test]
fn an_answer_with_an_unknown_field_is_not_a_heartbeat_answer() {
    let mut body: Value = serde_json::from_slice(
        control_key()
            .seal_answer(&answer(1))
            .unwrap()
            .body
            .as_bytes(),
    )
    .unwrap();
    body["extra"] = json!(1);
    assert!(serde_json::from_value::<HeartbeatAnswer>(body).is_err());
}

#[test]
fn an_answer_is_fresh_inside_the_retry_window_only() {
    let issued = answer(1);
    assert!(issued.is_fresh(NOW_MS, 20_000));
    assert!(issued.is_fresh(NOW_MS + 20_000, 20_000));
    assert!(!issued.is_fresh(NOW_MS + 20_001, 20_000));
    assert!(!issued.is_fresh(NOW_MS - 1, 20_000));
    assert!(!format!("{issued:?}").contains("join-token-text"));
}

#[test]
fn heartbeat_reports_and_calls_are_closed_vocabularies() {
    let report = HeartbeatReport {
        generation: 2,
        hb_seq: 9,
        nonce: nonce(1),
        presence: Presence {
            tv_connected: true,
            phones: 3,
        },
        start_phase: StartPhase::Pending,
        acked_seq: 4,
        applied: AppliedState {
            link_generation: 3,
            join_epoch: 7,
            members_revision: 5,
            safety_revision: 2,
        },
    };
    let mut value = serde_json::to_value(report).unwrap();
    assert_eq!(
        serde_json::from_value::<HeartbeatReport>(value.clone()).unwrap(),
        report
    );
    value["applied"]["extra"] = json!(1);
    assert!(serde_json::from_value::<HeartbeatReport>(value).is_err());
    for call in PortalCall::ALL {
        assert_eq!(serde_json::to_value(call).unwrap(), json!(call.key()));
        assert_eq!(PortalCall::from_key(call.key()), Some(call));
        assert_eq!(
            PortalCall::from_path(&call.path(&placement(5))),
            Some((placement(5), call))
        );
    }
    assert_eq!(PortalCall::ALL.len(), 10);
    assert_eq!(
        PortalCall::from_path("/internal/placement/zz/heartbeat"),
        None
    );
    assert_eq!(
        PortalCall::from_path(&format!("/internal/placement/{}/other", hex(&id16(5)))),
        None
    );
    assert_eq!(PlacementId::from_wire(&"0".repeat(32)), None);
}

// Round 2: secrets in every envelope, providers, symmetric frames

#[test]
fn no_envelope_prints_the_signing_key_the_join_token_or_a_provider_key() {
    let key = control_key();
    let sealed = key.seal_answer(&answer(1)).unwrap();
    let link_hex = hex(link_key().expose());
    let control_hex = hex(key.expose());
    let frame = descriptor().to_frame().unwrap();
    let shown = [
        format!("{sealed:?}"),
        format!("{:#?}", sealed),
        format!("{:?}", answer(1)),
        format!("{:#?}", answer(1)),
        format!("{:?}", answer(1).links),
        format!("{:?}", descriptor()),
        format!("{:#?}", descriptor()),
        format!("{:?}", descriptor().providers),
        format!("{:?}", descriptor().providers.keys),
        format!("{frame:?}"),
        format!("{:?}", key.sign_request(&request(), NOW_S, &nonce(1))),
        format!("{:?}", ControlNonceCache::default()),
        format!("{:?}", SecretBuffer::new()),
    ];
    for text in shown {
        for secret in [
            "join-token-text",
            "sk-canary-123",
            link_hex.as_str(),
            control_hex.as_str(),
        ] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
    }
    assert_eq!(format!("{sealed:?}"), "SealedAnswer { body: _, mac: _ }");
}

#[test]
fn a_secret_buffer_keeps_every_byte_across_growth() {
    use std::io::Write;
    let mut buffer = SecretBuffer::new();
    for _ in 0..1_000 {
        buffer.write_all(b"0123456789").unwrap();
    }
    assert_eq!(buffer.len(), 10_000);
    assert!(
        buffer
            .as_bytes()
            .chunks(10)
            .all(|chunk| chunk == b"0123456789")
    );
    assert!(!buffer.is_empty() && !buffer.overflowed());
}

#[test]
fn a_limited_secret_buffer_fails_on_the_write_that_passes_the_limit() {
    use std::io::Write;
    let mut buffer = SecretBuffer::with_limit(10);
    buffer.write_all(b"0123456789").unwrap();
    assert!(!buffer.overflowed());
    assert!(buffer.write_all(b"x").is_err());
    assert!(buffer.overflowed());
    assert_eq!(buffer.len(), 10);
    // A single oversized write is refused before anything is allocated for it.
    let mut other = SecretBuffer::with_limit(4);
    assert!(other.write_all(&[0; 1 << 20]).is_err());
    assert_eq!(other.len(), 0);
}

/// A writer that counts what a serializer offers it, and what it offers after a refusal.
struct CountingWriter {
    inner: SecretBuffer,
    writes: usize,
    refused: bool,
    writes_after_refusal: usize,
}

impl std::io::Write for CountingWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.writes += 1;
        if self.refused {
            self.writes_after_refusal += 1;
        }
        let result = self.inner.write(bytes);
        self.refused |= result.is_err();
        result
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn encoding_stops_at_the_limit_without_building_the_whole_payload() {
    let mut big = descriptor();
    big.providers.keys[0].key = SecretText::new("k".repeat(10 * MAXIMUM_FRAME_BYTES)).unwrap();
    assert_eq!(
        big.to_frame().unwrap_err().cause,
        DescriptorCause::ProvidersTooLarge
    );
    let mut wide = descriptor();
    wide.safety.lines = vec!["x".repeat(1_000); 200];
    assert_eq!(
        wide.to_frame().unwrap_err().cause,
        DescriptorCause::TooLarge
    );
    // Through a counting writer: the payload is about 200 KB, the buffer never holds more than
    // the limit, and the serializer is not asked for another byte after the refusal.
    let full = serde_json::to_vec(&wide).unwrap().len();
    assert!(full > 3 * MAXIMUM_FRAME_BYTES);
    let mut writer = CountingWriter {
        inner: SecretBuffer::with_limit(MAXIMUM_FRAME_BYTES),
        writes: 0,
        refused: false,
        writes_after_refusal: 0,
    };
    assert!(serde_json::to_writer(&mut writer, &wide).is_err());
    assert!(writer.refused && writer.inner.overflowed());
    assert!(writer.inner.len() <= MAXIMUM_FRAME_BYTES);
    assert_eq!(writer.writes_after_refusal, 0);
}

#[test]
fn an_inbound_answer_decodes_from_borrowed_hex_only() {
    let key = control_key();
    let sealed = key.seal_answer(&answer(1)).unwrap();
    let wire = serde_json::to_vec(&sealed).unwrap();
    let text = std::str::from_utf8(&wire).unwrap().to_owned();
    // The body travels as hex, so the secrets never appear in the wire text as such.
    assert!(!text.contains("join-token-text") && !text.contains("fence"));
    let read = SealedAnswer::from_slice(&wire).unwrap();
    assert!(key.open_answer(&nonce(1), &read).unwrap() == answer(1));
    let body = text
        .split("\"body\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_owned();
    let refusal_of = |frame: &str| {
        let error = SealedAnswer::from_slice(frame.as_bytes()).err().unwrap();
        // The refusal is typed and says nothing of the input.
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains(&body[..16]), "{shown}");
        error.cause
    };
    // A real escape of an even-length, otherwise valid hex body: the first digit as \u00XX.
    let first = body.chars().next().unwrap();
    let escaped_body = format!("\\u{:04x}{}", u32::from(first), &body[1..]);
    assert_eq!(escaped_body.len() - 5, body.len());
    let escaped = text.replacen(&body, &escaped_body, 1);
    assert!(escaped.contains("\\u00"));
    assert_eq!(refusal_of(&escaped), ControlAuthCause::Malformed);
    // A backslash anywhere refuses the frame before parsing, even in an unknown field.
    assert_eq!(
        refusal_of(&text.replacen('}', ",\"x\":\"\\n\"}", 1)),
        ControlAuthCause::Malformed
    );
    // Upper case, odd length, empty, a non-string and an unknown field are refused too.
    for bad in [
        body.to_uppercase(),
        body[..body.len() - 1].to_owned(),
        String::new(),
    ] {
        assert_eq!(
            refusal_of(&text.replacen(&body, &bad, 1)),
            ControlAuthCause::Malformed
        );
    }
    assert_eq!(
        refusal_of(&text.replacen(&format!("\"{body}\""), "7", 1)),
        ControlAuthCause::Malformed
    );
}

#[test]
fn a_status_report_never_prints_the_room_code() {
    let report: StatusReport = serde_json::from_value(status_json()).unwrap();
    for shown in [
        format!("{report:?}"),
        format!("{report:#?}"),
        format!("{:?}", report.room_code),
    ] {
        assert!(!shown.contains("ABCD"), "{shown}");
        assert!(shown.contains("redacted"));
    }
    assert_eq!(
        serde_json::to_value(&report).unwrap()["room_code"],
        json!("ABCD")
    );
}

#[test]
fn the_fake_monotonic_clock_saturates_and_never_goes_back() {
    let clock = FakeMonotonicClock::new();
    clock.advance_ms(u64::MAX - 1);
    clock.advance_ms(5);
    assert_eq!(crate::clock::MonotonicClock::elapsed_ms(&clock), u64::MAX);
}

fn provider_frame_change(edit: &dyn Fn(&mut Value)) -> Result<StartDescriptor, DescriptorCause> {
    let mut value = frame_json();
    edit(&mut value);
    StartDescriptor::from_frame(&serde_json::to_vec(&value).unwrap(), &expected())
        .map_err(|error| error.cause)
}

#[test]
fn the_text_provider_is_required_and_other_media_only_become_unavailable() {
    // No selection at all, or a selection without text: exit 65.
    for edit in [
        (&|v: &mut Value| {
            v["providers"] = json!({"selection": [], "keys": []});
        }) as &dyn Fn(&mut Value),
        &|v: &mut Value| v["providers"]["selection"] = json!([]),
        &|v: &mut Value| {
            v["providers"]["selection"][0]["capability"] = json!("image");
        },
        &|v: &mut Value| v["providers"]["keys"] = json!([]),
        &|v: &mut Value| v["providers"]["keys"][0]["provider"] = json!("other"),
    ] {
        let cause = provider_frame_change(edit).unwrap_err();
        assert_eq!(cause, DescriptorCause::ProviderKeyMissing);
        assert_eq!(
            DescriptorError { cause }.exit(),
            StartExit::ProviderKeyMissing
        );
    }
    // An image provider chosen without a key leaves text working and images unavailable.
    let read = provider_frame_change(&|v| {
        v["providers"]["selection"]
            .as_array_mut()
            .unwrap()
            .push(json!({"capability": "image", "provider": "pictures", "model": "p1"}));
    })
    .unwrap();
    assert!(read.providers.key_for(ProviderCapability::Text).is_some());
    assert!(read.providers.key_for(ProviderCapability::Image).is_none());
    assert!(read.providers.key_for(ProviderCapability::Voice).is_none());
}

#[test]
fn a_provider_chosen_or_keyed_twice_refuses_the_frame() {
    let twice = json!({"capability": "text", "provider": "acme", "model": "m2"});
    assert_eq!(
        provider_frame_change(&|v| v["providers"]["selection"]
            .as_array_mut()
            .unwrap()
            .push(twice.clone()))
        .unwrap_err(),
        DescriptorCause::ProviderConflict
    );
    assert_eq!(
        provider_frame_change(&|v| {
            let key = v["providers"]["keys"][0].clone();
            v["providers"]["keys"].as_array_mut().unwrap().push(key);
        })
        .unwrap_err(),
        DescriptorCause::ProviderConflict
    );
}

#[test]
fn to_frame_refuses_what_from_frame_refuses() {
    let mut old = descriptor();
    old.version = DESCRIPTOR_VERSION + 1;
    assert_eq!(
        old.to_frame().unwrap_err().cause,
        DescriptorCause::UnsupportedVersion
    );
    for origin in [
        "https://a.example:bogus",
        "ftp://a.example",
        "https://a.example/x",
    ] {
        let mut bad = descriptor();
        bad.public_origin = origin.into();
        assert_eq!(
            bad.to_frame().unwrap_err().cause,
            DescriptorCause::InvalidOrigin,
            "{origin}"
        );
    }
    let mut conflict = descriptor();
    conflict
        .providers
        .selection
        .push(conflict.providers.selection[0].clone());
    assert_eq!(
        conflict.to_frame().unwrap_err().cause,
        DescriptorCause::ProviderConflict
    );
}

#[test]
fn the_origin_rule_is_exact() {
    let accepted = [
        "https://a.example",
        "http://localhost:7879",
        "https://0123456789abcdef.tables.example:443",
        "http://127.0.0.1:65535",
        "https://a-b.example",
        "https://1.2.3.4",
        "https://999.example",
        "https://1.example",
    ];
    let refused = [
        "",
        "https://",
        "https://a.example:",
        "https://a.example:0",
        "https://a.example:070",
        "https://a.example:65536",
        "https://a.example:bogus",
        "https://a.example:80:80",
        "https://a.example/",
        "https://a.example?x",
        "https://a.example#x",
        "https://user@a.example",
        "https://-a.example",
        "https://a-.example",
        "https://a..example",
        "https://a.example.",
        "https://a b.example",
        "https://a_b.example",
        "HTTPS://a.example",
        "https://[::1]",
        "a.example",
        "https://256.0.0.1",
        "https://1.2.3",
        "https://01.2.3.4",
        "https://1.2.3.4.5",
        "https://999",
    ];
    for origin in accepted {
        let mut descriptor = descriptor();
        descriptor.public_origin = origin.into();
        assert!(descriptor.to_frame().is_ok(), "{origin}");
    }
    for origin in refused {
        let mut descriptor = descriptor();
        descriptor.public_origin = origin.into();
        assert_eq!(
            descriptor.to_frame().unwrap_err().cause,
            DescriptorCause::InvalidOrigin,
            "{origin}"
        );
    }
}

#[test]
fn origin_hosts_are_bounded_per_label_and_in_total() {
    let label = |length: usize| "a".repeat(length);
    let host = |labels: &[usize]| {
        labels
            .iter()
            .map(|length| label(*length))
            .collect::<Vec<_>>()
            .join(".")
    };
    let origin = |host: String| {
        let mut descriptor = descriptor();
        descriptor.public_origin = format!("https://{host}");
        descriptor
            .to_frame()
            .map(|_| ())
            .map_err(|error| error.cause)
    };
    assert_eq!(origin(host(&[63])), Ok(()));
    assert_eq!(origin(host(&[64])), Err(DescriptorCause::InvalidOrigin));
    // 63 + 1 + 63 + 1 + 63 + 1 + 61 = 253 bytes is the longest host; one more is refused.
    assert_eq!(origin(host(&[63, 63, 63, 61])), Ok(()));
    assert_eq!(
        origin(host(&[63, 63, 63, 62])),
        Err(DescriptorCause::InvalidOrigin)
    );
}

#[test]
fn the_heartbeat_answer_and_safety_profile_print_counts_not_text() {
    let mut with_text = answer(1);
    with_text.safety.lines = vec!["spiders-private-line".into()];
    for shown in [
        format!("{with_text:?}"),
        format!("{with_text:#?}"),
        format!("{:?}", with_text.safety),
        format!("{:?}", descriptor().safety),
    ] {
        for private in ["spiders", "gore", "private-line", "join-token-text"] {
            assert!(!shown.contains(private), "{private} in {shown}");
        }
    }
    assert!(format!("{:?}", with_text.safety).contains("1 entries"));
}

#[test]
fn hosts_that_end_in_a_number_must_be_exact_dotted_decimal() {
    // WHATWG URL: a last label of digits, or 0x and hex digits, makes the host an IPv4 address.
    let check = |origin: &str| {
        let mut descriptor = descriptor();
        descriptor.public_origin = origin.into();
        descriptor
            .to_frame()
            .map(|_| ())
            .map_err(|error| error.cause)
    };
    for accepted in [
        "https://127.0.0.1",
        "https://example.0xg",
        "https://example.0a",
        "https://0x.example",
        "https://example.x10",
        "https://0x10.example",
    ] {
        assert_eq!(check(accepted), Ok(()), "{accepted}");
    }
    for refused in [
        "https://example.0x10",
        "https://example.0X10",
        "https://example.0x",
        "https://0x7f.1",
        "https://0x7f.0x0.0x0.0x1",
        "https://127.0.0.0x1",
        "https://example.08",
        "https://example.07",
        "https://example.1",
        "https://0x7f000001",
        "https://017700000001",
        "https://127.1",
        "https://127.000.000.001",
    ] {
        assert_eq!(
            check(refused),
            Err(DescriptorCause::InvalidOrigin),
            "{refused}"
        );
    }
}
