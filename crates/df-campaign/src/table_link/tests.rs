use std::collections::HashSet;

use serde_json::{Value, json};

use super::callback::*;
use super::descriptor::*;
use super::status::*;
use super::token::*;
use super::{PlacementId, SecretText, WireId, WireIdentity};
use crate::clock::FakeClock;
use crate::secrets::hex;
use df_types::{CampaignId, MemberId, OperationId, SessionId, TenantId};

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

// ---- token ---------------------------------------------------------------------------------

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
    let text = link_key()
        .mint(&claims(LinkRole::Seat))
        .unwrap()
        .as_str()
        .to_owned();
    let fields: Vec<&str> = text.split('.').collect();
    let mut variants = Vec::new();
    for (index, replacement) in [
        (1, "join"),
        (3, "4"),
        (4, "1"),
        (5, "99999999999"),
        (6, "ffffffffffffffffffffffffffffffff"),
        (7, "03030303030303030303030303030303"),
    ] {
        let mut changed = fields.clone();
        changed[index] = replacement;
        variants.push(changed.join("."));
    }
    let mut flipped = text.clone();
    flipped.pop();
    flipped.push(if text.ends_with('0') { '1' } else { '0' });
    variants.push(flipped);
    for variant in variants {
        let cause = refusal(verify(&variant, LinkRole::Seat, &clock));
        // A join token must name no member, so that variant is refused as malformed first.
        assert!(
            matches!(cause, TokenCause::BadMac | TokenCause::Malformed),
            "{variant}: {cause:?}"
        );
    }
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

// ---- derived-secret independence -------------------------------------------------------------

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

// ---- start exits and status ------------------------------------------------------------------

#[test]
fn start_exits_use_codes_64_to_73_in_the_documented_order() {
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
    ];
    assert_eq!(expected.len(), StartExit::ALL.len());
    for (exit, code) in expected {
        assert_eq!(exit.code(), code);
        assert_eq!(StartExit::from_code(i32::from(code)), Some(exit));
        assert_eq!(serde_json::to_value(exit).unwrap(), json!(exit.key()));
        assert_eq!(StartExit::from_key(exit.key()), Some(exit));
    }
    for other in [0, 1, 63, 74, 137, -1] {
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
    assert!(ended.matches(SessionPhase::Ended));
    assert!(!RunState::AwaitingClaim.matches(SessionPhase::Lobby));
    assert!(RunState::Lobby { open: true }.matches(SessionPhase::Lobby));
    assert!(!RunState::Preparing.matches(SessionPhase::Active));
}

// ---- descriptor ------------------------------------------------------------------------------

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
    serde_json::from_slice(&descriptor().to_frame().unwrap()).unwrap()
}

fn refused(frame: &[u8]) -> DescriptorCause {
    StartDescriptor::from_frame(frame, &expected())
        .unwrap_err()
        .cause
}

#[test]
fn a_descriptor_frame_round_trips_through_stdin_bytes() {
    let frame = descriptor().to_frame().unwrap();
    let read = StartDescriptor::from_frame(&frame, &expected()).unwrap();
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

// ---- control HMAC ------------------------------------------------------------------------------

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

#[test]
fn the_nonce_cache_forgets_with_the_window_and_is_bounded() {
    let key = control_key();
    let clock = FakeClock::at(NOW_MS);
    let mut cache = ControlNonceCache::new(2);
    let signed = |seed: u8, ts: u64| key.sign_request(&request(), ts, &nonce(seed));
    for seed in [1, 2] {
        assert!(
            key.verify_request(
                signed(seed, NOW_S).as_header_value(),
                &request(),
                &clock,
                &mut cache
            )
            .is_ok()
        );
    }
    assert_eq!(
        control_failure(key.verify_request(
            signed(3, NOW_S).as_header_value(),
            &request(),
            &clock,
            &mut cache
        )),
        ControlAuthCause::CacheFull
    );
    // A forged request never occupies a slot, and a full cache still answers a replay as one.
    let mut forged = signed(4, NOW_S).as_header_value().to_owned();
    forged.pop();
    forged.push('0');
    assert_ne!(
        control_failure(key.verify_request(&forged, &request(), &clock, &mut cache)),
        ControlAuthCause::Replayed
    );
    // After the window the old nonces are gone; the same nonce with a fresh timestamp works.
    clock.set_ms((NOW_S + 31) * 1_000);
    assert!(
        key.verify_request(
            signed(1, NOW_S + 31).as_header_value(),
            &request(),
            &clock,
            &mut cache
        )
        .is_ok()
    );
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

// ---- heartbeat ---------------------------------------------------------------------------------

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
    let tampered = SealedAnswer {
        body: sealed.body.replace("\"fence\":12", "\"fence\":13"),
        mac: sealed.mac.clone(),
    };
    assert_eq!(
        failure(&key, &nonce(1), &tampered),
        ControlAuthCause::BadMac
    );
    let short = SealedAnswer {
        body: sealed.body.clone(),
        mac: "ab".into(),
    };
    assert_eq!(
        failure(&key, &nonce(1), &short),
        ControlAuthCause::Malformed
    );
}

#[test]
fn an_answer_with_an_unknown_field_is_not_a_heartbeat_answer() {
    let mut body: Value =
        serde_json::from_str(&control_key().seal_answer(&answer(1)).unwrap().body).unwrap();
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
