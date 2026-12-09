use std::sync::Arc;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};

use df_customer::{
    HostConfig, OAuthAuthorize, OAuthExchange, OAuthFailure, OAuthProvider, OAuthSecret,
    pkce_challenge,
};

use super::*;
use crate::KeySource;
use crate::fake_keys::{FakeKeys, TestKey};

const KID: &str = "kid-a";

fn header() -> Value {
    json!({"alg":"RS256","kid":KID,"typ":"JWT"})
}

fn sign(value: &Value) -> String {
    TestKey::A.sign(&header().to_string(), &value.to_string())
}

fn key_source() -> FakeKeys {
    FakeKeys::publishing(&[(KID, TestKey::A)], 3600)
}

fn claims() -> Value {
    json!({"iss":"https://accounts.google.com","sub":"subject","aud":"client", "exp":2000,
        "iat":900,"nonce":"nonce","email":"google@example.test","email_verified":true})
}

async fn validate_token(
    token: &str,
    source: &FakeKeys,
    fresh: bool,
) -> Result<df_customer::OAuthIdentity, OAuthFailure> {
    let request = OAuthExchange {
        code: &OAuthSecret::new("code".to_owned()),
        verifier: &OAuthSecret::new("verifier".to_owned()),
        nonce: &OAuthSecret::new("nonce".to_owned()),
        now_s: 1000,
        require_fresh: fresh,
    };
    let keys = super::keys::Keys::new(Arc::new(source.clone()));
    let key = keys.key_for(&super::claims::key_id(token)?).await?;
    super::claims::validate(token, "client", &request, &key)
}

async fn validate(value: Value, fresh: bool) -> Result<df_customer::OAuthIdentity, OAuthFailure> {
    validate_token(&sign(&value), &key_source(), fresh).await
}

#[test]
fn authorization_contains_exact_google_parameters_and_s256_vector() {
    let hosts = HostConfig::local("http://127.0.0.1:8099").unwrap();
    let google = Google::new(
        Config::new(
            "client".to_owned(),
            OAuthSecret::new("secret".to_owned()),
            &hosts,
        )
        .unwrap(),
    )
    .unwrap();
    let verifier = OAuthSecret::new("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".to_owned());
    let url = google
        .authorize(OAuthAuthorize {
            state: &OAuthSecret::new("a&b".to_owned()),
            nonce: &OAuthSecret::new("nonce".to_owned()),
            challenge: pkce_challenge(&verifier),
            require_fresh: true,
        })
        .unwrap();
    let url = reqwest::Url::parse(url.expose()).unwrap();
    assert_eq!(
        url.origin().ascii_serialization(),
        "https://accounts.google.com"
    );
    assert_eq!(url.path(), "/o/oauth2/v2/auth");
    let pairs: std::collections::HashMap<_, _> = url.query_pairs().collect();
    for (key, value) in [
        ("state", "a&b"),
        ("nonce", "nonce"),
        ("scope", "openid email profile"),
        ("response_type", "code"),
        ("client_id", "client"),
        (
            "redirect_uri",
            "http://127.0.0.1:8099/app/api/oauth/google/callback",
        ),
        ("code_challenge_method", "S256"),
        (
            "code_challenge",
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
        ),
        ("max_age", "0"),
        ("prompt", "select_account"),
    ] {
        assert_eq!(pairs.get(key).unwrap(), value);
    }
}

#[tokio::test]
async fn claims_reject_wrong_issuer_audience_party_expiry_nonce_and_unverified_email() {
    assert!(validate(claims(), false).await.is_ok());
    for (key, value) in [
        ("iss", json!("evil")),
        ("aud", json!("evil")),
        ("azp", json!("evil")),
        ("azp", Value::Null),
        ("exp", json!(1000)),
        ("iat", json!(1100)),
        ("nonce", json!("wrong")),
        ("email_verified", json!(false)),
    ] {
        let mut data = claims();
        data[key] = value;
        assert!(validate(data, false).await.is_err(), "{key}");
    }
}

#[tokio::test]
async fn fresh_authentication_requires_recent_auth_time() {
    assert!(matches!(
        validate(claims(), true).await,
        Err(OAuthFailure::FreshAuthenticationRequired)
    ));
    let mut data = claims();
    data["auth_time"] = json!(699);
    assert!(validate(data.clone(), true).await.is_err());
    data["auth_time"] = json!(700);
    assert!(validate(data, true).await.is_ok());
}

#[tokio::test]
async fn fake_codes_are_bound_to_pkce_nonce_and_single_use() {
    let fake = fake::FakeGoogle::new("http://127.0.0.1:8099");
    let state = OAuthSecret::new("state".to_owned());
    let nonce = OAuthSecret::new("nonce".to_owned());
    let verifier = OAuthSecret::new("verifier".to_owned());
    fake.authorize(OAuthAuthorize {
        state: &state,
        nonce: &nonce,
        challenge: pkce_challenge(&verifier),
        require_fresh: false,
    })
    .unwrap();
    let exchange = || OAuthExchange {
        code: &state,
        verifier: &verifier,
        nonce: &nonce,
        now_s: 1000,
        require_fresh: false,
    };
    assert!(fake.exchange(exchange()).await.is_ok());
    assert!(matches!(
        fake.exchange(exchange()).await,
        Err(OAuthFailure::Rejected)
    ));
    for (wrong_verifier, wrong_nonce) in [(true, false), (false, true)] {
        fake.authorize(OAuthAuthorize {
            state: &state,
            nonce: &nonce,
            challenge: pkce_challenge(&verifier),
            require_fresh: false,
        })
        .unwrap();
        let wrong = OAuthSecret::new("wrong".to_owned());
        assert!(matches!(
            fake.exchange(OAuthExchange {
                code: &state,
                verifier: if wrong_verifier { &wrong } else { &verifier },
                nonce: if wrong_nonce { &wrong } else { &nonce },
                now_s: 1000,
                require_fresh: false,
            })
            .await,
            Err(OAuthFailure::Rejected)
        ));
        assert!(fake.exchange(exchange()).await.is_err());
    }
}

#[tokio::test]
async fn fake_cancellation_returns_state_and_no_authorization_code() {
    let fake = fake::FakeGoogle::new("http://127.0.0.1:8099");
    let state = OAuthSecret::new("cancel-state".to_owned());
    let nonce = OAuthSecret::new("nonce".to_owned());
    fake.cancel_next_authorization().unwrap();
    let answer = fake
        .authorize(OAuthAuthorize {
            state: &state,
            nonce: &nonce,
            challenge: [0; 32],
            require_fresh: false,
        })
        .unwrap();
    let url = reqwest::Url::parse(answer.expose()).unwrap();
    let fields: std::collections::HashMap<_, _> = url.query_pairs().collect();
    assert_eq!(fields.get("state").unwrap(), "cancel-state");
    assert_eq!(fields.get("error").unwrap(), "access_denied");
    assert!(!fields.contains_key("code"));
}

#[tokio::test(start_paused = true)]
async fn fake_abandoned_codes_expire_and_failure_controls_do_not_retain_codes() {
    let fake = fake::FakeGoogle::new("http://127.0.0.1:8099");
    let nonce = OAuthSecret::new("nonce".to_owned());
    let verifier = OAuthSecret::new("verifier".to_owned());
    for number in 0..128 {
        fake.authorize(OAuthAuthorize {
            state: &OAuthSecret::new(number.to_string()),
            nonce: &nonce,
            challenge: pkce_challenge(&verifier),
            require_fresh: false,
        })
        .unwrap();
    }
    let state = OAuthSecret::new("after-expiry".to_owned());
    assert!(
        fake.authorize(OAuthAuthorize {
            state: &state,
            nonce: &nonce,
            challenge: pkce_challenge(&verifier),
            require_fresh: false
        })
        .is_err()
    );
    tokio::time::advance(std::time::Duration::from_secs(600)).await;
    for failure in [
        OAuthFailure::EmailNotVerified,
        OAuthFailure::Unavailable,
        OAuthFailure::Malformed,
        OAuthFailure::FreshAuthenticationRequired,
    ] {
        fake.authorize(OAuthAuthorize {
            state: &state,
            nonce: &nonce,
            challenge: pkce_challenge(&verifier),
            require_fresh: false,
        })
        .unwrap();
        fake.fail_next_exchange(failure).unwrap();
        let result = fake
            .exchange(OAuthExchange {
                code: &state,
                verifier: &verifier,
                nonce: &nonce,
                now_s: 1000,
                require_fresh: false,
            })
            .await;
        assert!(matches!(result,Err(error) if error==failure));
    }
}

async fn transport_exchange(
    response: Option<(u16, Vec<u8>)>,
) -> (Result<df_customer::OAuthIdentity, OAuthFailure>, String) {
    delayed_transport_exchange(response, 0).await
}

async fn delayed_transport_exchange(
    response: Option<(u16, Vec<u8>)>,
    delay_s: u64,
) -> (Result<df_customer::OAuthIdentity, OAuthFailure>, String) {
    let mut endpoint = super::token_endpoint::Endpoint::open().await;
    let hosts = HostConfig::local("http://127.0.0.1:8099").unwrap();
    let google = Google::loopback_fixture(
        Config::new(
            "client".to_owned(),
            OAuthSecret::new("test-secret".to_owned()),
            &hosts,
        )
        .unwrap(),
        &endpoint.url,
        Arc::new(key_source()),
    )
    .unwrap();
    let exchange = tokio::spawn(async move {
        google
            .exchange(OAuthExchange {
                code: &OAuthSecret::new("code&value".to_owned()),
                verifier: &OAuthSecret::new("verifier".to_owned()),
                nonce: &OAuthSecret::new("nonce".to_owned()),
                now_s: 1000,
                require_fresh: false,
            })
            .await
    });
    let request = (&mut endpoint.request).await.unwrap();
    if delay_s > 0 {
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(delay_s)).await;
        tokio::time::resume();
    }
    let timeout = response.is_none();
    endpoint.release.take().unwrap().send(response).unwrap();
    if timeout {
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(11)).await;
    }
    let result = exchange.await.unwrap();
    if timeout {
        tokio::time::resume();
    }
    (result, request)
}

#[tokio::test]
async fn token_endpoint_claim_expiring_during_exchange_is_refused() {
    let mut data = claims();
    data["exp"] = json!(1001);
    let token = sign(&data);
    let response = serde_json::to_vec(&json!({"id_token":token})).unwrap();
    let (result, _) = delayed_transport_exchange(Some((200, response)), 2).await;
    assert!(matches!(result, Err(OAuthFailure::Rejected)));
}

#[tokio::test]
async fn token_endpoint_exchange_sends_server_form_and_discards_other_tokens() {
    let token = sign(&claims());
    let body = serde_json::to_vec(
        &json!({"id_token":token,"access_token":"discarded","refresh_token":"discarded"}),
    )
    .unwrap();
    let (result, request) = transport_exchange(Some((200, body))).await;
    assert_eq!(result.unwrap().subject, "subject");
    assert!(request.starts_with("POST /token HTTP/1.1"));
    let body = request.split_once("\r\n\r\n").unwrap().1;
    let url = reqwest::Url::parse(&format!("http://127.0.0.1/?{body}")).unwrap();
    let fields: std::collections::HashMap<_, _> = url.query_pairs().collect();
    for (key, value) in [
        ("grant_type", "authorization_code"),
        ("code", "code&value"),
        ("client_id", "client"),
        ("client_secret", "test-secret"),
        ("code_verifier", "verifier"),
        (
            "redirect_uri",
            "http://127.0.0.1:8099/app/api/oauth/google/callback",
        ),
    ] {
        assert_eq!(fields.get(key).unwrap(), value);
    }
}

#[tokio::test]
async fn token_endpoint_refuses_non_success_oversize_malformed_and_timeout() {
    for (response, expected) in [
        (Some((400, b"refused".to_vec())), OAuthFailure::Rejected),
        (
            Some((500, b"unavailable".to_vec())),
            OAuthFailure::Unavailable,
        ),
        (Some((302, b"redirect".to_vec())), OAuthFailure::Rejected),
        (Some((200, vec![b'x'; 65537])), OAuthFailure::Oversize),
        (Some((200, b"{}".to_vec())), OAuthFailure::Malformed),
        (None, OAuthFailure::Timeout),
    ] {
        let (result, _) = transport_exchange(response).await;
        assert!(
            matches!(result,Err(error) if error==expected),
            "expected {expected:?}"
        );
    }
}

#[test]
fn oauth_secrets_are_redacted() {
    let secret = OAuthSecret::new("never-print-me".to_owned());
    assert_eq!(format!("{secret:?}"), "OAuthSecret(<redacted>)");
}

fn forged(token: &str, payload: &Value) -> String {
    let mut parts = token.split('.');
    let header = parts.next().unwrap();
    let signature = parts.nth(1).unwrap();
    format!(
        "{header}.{}.{signature}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(payload).unwrap())
    )
}

fn header_with(alg: &str) -> Value {
    json!({"alg":alg,"kid":KID})
}

#[tokio::test]
async fn unsigned_and_placeholder_signature_tokens_are_refused() {
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims()).unwrap());
    let encode = |value: Value| URL_SAFE_NO_PAD.encode(serde_json::to_vec(&value).unwrap());
    let source = key_source();
    for token in [
        format!("header.{payload}.signature"),
        format!("{}.{payload}.c2ln", encode(header_with("RS256"))),
        format!("{}.{payload}.", encode(header_with("none"))),
        format!("{}.{payload}.c2ln", encode(header_with("none"))),
        format!("{}.{payload}.c2ln", encode(header_with("HS256"))),
    ] {
        assert!(
            validate_token(&token, &source, false).await.is_err(),
            "{token}"
        );
    }
}

#[tokio::test]
async fn token_with_altered_claims_or_wrong_key_is_refused() {
    let source = key_source();
    let genuine = sign(&claims());
    let mut other = claims();
    other["sub"] = json!("someone-else");
    assert!(matches!(
        validate_token(&forged(&genuine, &other), &source, false).await,
        Err(OAuthFailure::Rejected)
    ));
    let wrong_signer = TestKey::B.sign(&header().to_string(), &claims().to_string());
    assert!(matches!(
        validate_token(&wrong_signer, &source, false).await,
        Err(OAuthFailure::Rejected)
    ));
    assert!(validate_token(&genuine, &source, false).await.is_ok());
}

#[tokio::test]
async fn unknown_key_id_and_malformed_key_documents_are_refused() {
    let source = key_source();
    let unknown = TestKey::A.sign(r#"{"alg":"RS256","kid":"other"}"#, &claims().to_string());
    assert!(matches!(
        validate_token(&unknown, &source, false).await,
        Err(OAuthFailure::Rejected)
    ));
    let missing_kid = TestKey::A.sign(r#"{"alg":"RS256"}"#, &claims().to_string());
    assert!(matches!(
        validate_token(&missing_kid, &source, false).await,
        Err(OAuthFailure::Malformed)
    ));
    for document in [
        json!({"keys":[{"kid":KID,"kty":"RSA","n":"AQAB","e":"AQAB"}]}),
        json!({"keys":[{"kid":KID,"kty":"oct","k":"c2VjcmV0"}]}),
        json!({"nokeys":true}),
    ] {
        let hostile = key_source();
        hostile.publish_document(&document.to_string());
        assert!(
            validate_token(&sign(&claims()), &hostile, false)
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn keys_are_cached_until_expiry_and_refetched_for_rotation() {
    let source = FakeKeys::publishing(&[(KID, TestKey::A)], 300);
    let (keys, clock) = clocked(&source);
    at(&keys, &clock, KID, 1000).await.unwrap();
    at(&keys, &clock, KID, 1299).await.unwrap();
    assert_eq!(source.fetches(), 1);
    at(&keys, &clock, KID, 1300).await.unwrap();
    assert_eq!(source.fetches(), 2);

    source.publish(&[(KID, TestKey::A), ("kid-b", TestKey::B)]);
    assert!(at(&keys, &clock, "kid-b", 1310).await.is_err());
    assert_eq!(source.fetches(), 2, "unknown kid must not force a refetch");
    assert!(at(&keys, &clock, "kid-b", 1361).await.is_ok());
    assert_eq!(source.fetches(), 3);

    source.fail_fetches(OAuthFailure::Unavailable);
    assert!(matches!(
        at(&keys, &clock, KID, 100_000).await,
        Err(OAuthFailure::Unavailable)
    ));
}

#[tokio::test]
async fn token_endpoint_refuses_a_forged_id_token() {
    let mut data = claims();
    data["email"] = json!("victim@example.test");
    let token = forged(&sign(&claims()), &data);
    let response = serde_json::to_vec(&json!({"id_token":token})).unwrap();
    let (result, _) = transport_exchange(Some((200, response))).await;
    assert!(matches!(result, Err(OAuthFailure::Rejected)));
}

#[tokio::test]
async fn keys_are_never_cached_longer_than_the_publisher_allows() {
    let short = FakeKeys::publishing(&[(KID, TestKey::A)], 30);
    let (keys, clock) = clocked(&short);
    at(&keys, &clock, KID, 1000).await.unwrap();
    at(&keys, &clock, KID, 1029).await.unwrap();
    assert_eq!(short.fetches(), 1);
    at(&keys, &clock, KID, 1030).await.unwrap();
    assert_eq!(
        short.fetches(),
        2,
        "a 30 s lifetime is not stretched to a minute"
    );

    let none = FakeKeys::publishing(&[(KID, TestKey::A)], 0);
    let (keys, clock) = clocked(&none);
    at(&keys, &clock, KID, 1000).await.unwrap();
    at(&keys, &clock, KID, 1000).await.unwrap();
    assert_eq!(
        none.fetches(),
        2,
        "no max-age means no reuse beyond the request"
    );
}

#[tokio::test]
async fn a_validly_signed_token_with_a_refused_algorithm_is_rejected_before_any_key_is_used() {
    let source = key_source();
    for alg in ["none", "HS256", "RS512", "rs256"] {
        let token = TestKey::A.sign(
            &json!({"alg":alg,"kid":KID}).to_string(),
            &claims().to_string(),
        );
        assert!(matches!(
            validate_token(&token, &source, false).await,
            Err(OAuthFailure::Rejected)
        ));
        assert_eq!(source.fetches(), 0, "{alg}: no key was fetched");
    }
}

fn clocked(source: &FakeKeys) -> (super::keys::Keys, Arc<std::sync::atomic::AtomicU64>) {
    let clock = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let reader = clock.clone();
    let keys = super::keys::Keys::with_clock(
        Arc::new(source.clone()),
        Arc::new(move || reader.load(std::sync::atomic::Ordering::SeqCst)),
    );
    (keys, clock)
}

async fn at(
    keys: &super::keys::Keys,
    clock: &std::sync::atomic::AtomicU64,
    kid: &str,
    now_s: u64,
) -> Result<super::keys::SigningKey, OAuthFailure> {
    clock.store(now_s * 1000, std::sync::atomic::Ordering::SeqCst);
    keys.key_for(kid).await
}

#[tokio::test]
async fn a_validly_signed_token_naming_critical_extensions_is_rejected() {
    let source = key_source();
    for header in [
        r#"{"alg":"RS256","kid":"kid-a","crit":["exp"],"exp":true}"#,
        r#"{"alg":"RS256","kid":"kid-a","crit":["unknown-extension"],"unknown-extension":1}"#,
        r#"{"alg":"RS256","kid":"kid-a","crit":[]}"#,
        r#"{"alg":"RS256","kid":"kid-a","crit":null}"#,
        r#"{"alg":"RS256","kid":"kid-a","crit":"exp"}"#,
    ] {
        let token = TestKey::A.sign(header, &claims().to_string());
        assert!(matches!(
            validate_token(&token, &source, false).await,
            Err(OAuthFailure::Rejected)
        ));
        assert_eq!(source.fetches(), 0);
    }
}

#[tokio::test]
async fn an_oversize_key_document_from_any_source_is_refused_before_parsing() {
    let source = key_source();
    source.publish_document(&format!(
        r#"{{"keys":[],"padding":"{}"}}"#,
        "x".repeat(70_000)
    ));
    let (keys, clock) = clocked(&source);
    assert!(matches!(
        at(&keys, &clock, KID, 1000).await,
        Err(OAuthFailure::Oversize)
    ));
}

#[tokio::test]
async fn unusable_keys_in_the_set_do_not_break_the_usable_ones() {
    let source = key_source();
    source.publish_among_unusable_keys(&[(KID, TestKey::A)]);
    assert!(
        validate_token(&sign(&claims()), &source, false)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn the_configured_jwks_file_is_the_key_source() {
    let dir = std::env::temp_dir().join(format!("df-google-jwks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("keys.json");
    let published = key_source();
    let document = KeySource::fetch(&published).await.unwrap().body;
    std::fs::write(&path, document).unwrap();
    let hosts = HostConfig::local("http://127.0.0.1:8099").unwrap();
    let config = Config::new(
        "client".to_owned(),
        OAuthSecret::new("secret".to_owned()),
        &hosts,
    )
    .unwrap()
    .with_key_source(KeySourceConfig::JwksFile(path.clone()));
    let google = Google::new(config).unwrap();
    assert!(
        google.keys.key_for(KID).await.is_ok(),
        "the provider reads the configured file"
    );
    assert!(google.keys.key_for("other").await.is_err());
    // The file grows past the bound: refused by the bounded read, never loaded whole.
    std::fs::write(&path, vec![b' '; 70_000]).unwrap();
    let source = super::keys::JwksFile::new(path);
    assert!(matches!(
        crate::KeySource::fetch(&source).await,
        Err(OAuthFailure::Oversize)
    ));
    drop(published);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A key source whose download takes ten seconds of the cache's clock.
struct SlowKeys {
    inner: FakeKeys,
    clock: Arc<std::sync::atomic::AtomicU64>,
}

impl crate::KeySource for SlowKeys {
    fn fetch(&self) -> crate::KeyCall<'_> {
        self.clock
            .fetch_add(10_000, std::sync::atomic::Ordering::SeqCst);
        self.inner.fetch()
    }
}

#[tokio::test]
async fn freshness_counts_from_the_start_of_the_request_not_the_end_of_the_download() {
    let clock = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let slow = SlowKeys {
        inner: FakeKeys::publishing(&[(KID, TestKey::A)], 30),
        clock: clock.clone(),
    };
    let reader = clock.clone();
    let keys = super::keys::Keys::with_clock(
        Arc::new(slow),
        Arc::new(move || reader.load(std::sync::atomic::Ordering::SeqCst)),
    );
    keys.key_for(KID).await.unwrap();
    clock.store(29_000, std::sync::atomic::Ordering::SeqCst);
    keys.key_for(KID).await.unwrap();
    // 29 s after the start the entry is still fresh: no second download (which would have added
    // another ten seconds to the clock).
    assert_eq!(clock.load(std::sync::atomic::Ordering::SeqCst), 29_000);
    clock.store(31_000, std::sync::atomic::Ordering::SeqCst);
    keys.key_for(KID).await.unwrap();
    assert_eq!(
        clock.load(std::sync::atomic::Ordering::SeqCst),
        41_000,
        "at 31 s the 30 s entry had expired, although only 21 s had passed since it was stored"
    );
}

#[tokio::test]
async fn a_failed_refresh_is_not_retried_until_the_interval_has_passed() {
    let source = FakeKeys::publishing(&[(KID, TestKey::A)], 300);
    source.fail_fetches(OAuthFailure::Unavailable);
    let (keys, clock) = clocked(&source);
    for now_s in [1000, 1000, 1001, 1004] {
        assert!(matches!(
            at(&keys, &clock, KID, now_s).await,
            Err(OAuthFailure::Unavailable)
        ));
    }
    assert_eq!(
        source.fetches(),
        1,
        "an outage costs one fetch per interval"
    );
    assert!(matches!(
        at(&keys, &clock, KID, 1005).await,
        Err(OAuthFailure::Unavailable)
    ));
    assert_eq!(source.fetches(), 2);
}

#[tokio::test]
async fn a_fresh_known_key_is_served_after_a_refresh_for_another_key_failed() {
    let source = FakeKeys::publishing(&[(KID, TestKey::A)], 300);
    let (keys, clock) = clocked(&source);
    at(&keys, &clock, KID, 1000).await.unwrap();
    source.fail_fetches(OAuthFailure::Unavailable);
    assert!(at(&keys, &clock, "unknown", 1100).await.is_err());
    assert_eq!(source.fetches(), 2);
    assert!(at(&keys, &clock, KID, 1101).await.is_ok());
    assert_eq!(source.fetches(), 2, "the cached key needs no fetch");
}

#[tokio::test]
async fn keys_published_without_a_reuse_lifetime_are_not_held_after_the_request() {
    let source = FakeKeys::publishing(&[(KID, TestKey::A)], 0);
    let (keys, clock) = clocked(&source);
    at(&keys, &clock, KID, 1000).await.unwrap();
    source.fail_fetches(OAuthFailure::Unavailable);
    assert!(
        matches!(
            at(&keys, &clock, KID, 1000).await,
            Err(OAuthFailure::Unavailable)
        ),
        "a no-store key is gone, not served from memory"
    );
}

#[tokio::test]
async fn a_slow_failed_refresh_still_pauses_the_next_refresh_from_when_it_ended() {
    let clock = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let source = FakeKeys::publishing(&[(KID, TestKey::A)], 300);
    source.fail_fetches(OAuthFailure::Unavailable);
    let slow = SlowKeys {
        inner: source,
        clock: clock.clone(),
    };
    let reader = clock.clone();
    let keys = super::keys::Keys::with_clock(
        Arc::new(slow),
        Arc::new(move || reader.load(std::sync::atomic::Ordering::SeqCst)),
    );
    assert!(keys.key_for(KID).await.is_err());
    // The fetch took ten seconds; counted from its start the pause would be over.
    assert_eq!(clock.load(std::sync::atomic::Ordering::SeqCst), 10_000);
    assert!(keys.key_for(KID).await.is_err());
    assert_eq!(
        clock.load(std::sync::atomic::Ordering::SeqCst),
        10_000,
        "no second download began"
    );
}

/// A key source that answers with a failure only when the test opens its gate.
struct GatedFailure {
    fetches: Arc<std::sync::atomic::AtomicUsize>,
    gate: Arc<tokio::sync::Notify>,
}

impl crate::KeySource for GatedFailure {
    fn fetch(&self) -> crate::KeyCall<'_> {
        self.fetches
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let gate = self.gate.clone();
        Box::pin(async move {
            gate.notified().await;
            Err(OAuthFailure::Unavailable)
        })
    }
}

#[tokio::test]
async fn callers_that_give_up_leave_one_refresh_running_and_its_failure_is_kept() {
    let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let gate = Arc::new(tokio::sync::Notify::new());
    let keys = super::keys::Keys::new(Arc::new(GatedFailure {
        fetches: fetches.clone(),
        gate: gate.clone(),
    }));
    // Eight callers each give up after one scheduling turn, while the fetch waits at its gate.
    for _ in 0..8 {
        tokio::select! {
            _ = keys.key_for(KID) => panic!("the refresh cannot have ended"),
            () = tokio::task::yield_now() => {}
        }
    }
    gate.notify_one();
    assert!(matches!(
        keys.key_for(KID).await,
        Err(OAuthFailure::Unavailable)
    ));
    assert_eq!(
        fetches.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "one refresh served every caller, those that left included"
    );
    assert!(keys.key_for(KID).await.is_err());
    assert_eq!(fetches.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn concurrent_lookups_during_an_outage_share_one_fetch() {
    let source = FakeKeys::publishing(&[(KID, TestKey::A)], 300);
    source.fail_fetches(OAuthFailure::Unavailable);
    let keys = Arc::new(super::keys::Keys::new(Arc::new(source.clone())));
    let lookups: Vec<_> = (0..8)
        .map(|_| {
            let keys = keys.clone();
            tokio::spawn(async move { keys.key_for(KID).await.is_err() })
        })
        .collect();
    for lookup in lookups {
        assert!(lookup.await.unwrap());
    }
    assert_eq!(source.fetches(), 1);
}

/// A key source whose answer waits for the test and counts its fetches.
struct GatedKeys {
    inner: FakeKeys,
    fetches: Arc<std::sync::atomic::AtomicUsize>,
    gate: Arc<tokio::sync::Notify>,
}

impl crate::KeySource for GatedKeys {
    fn fetch(&self) -> crate::KeyCall<'_> {
        self.fetches
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let gate = self.gate.clone();
        let inner = self.inner.fetch();
        Box::pin(async move {
            gate.notified().await;
            inner.await
        })
    }
}

#[tokio::test]
async fn many_callers_share_one_successful_zero_reuse_refresh() {
    let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let gate = Arc::new(tokio::sync::Notify::new());
    let keys = Arc::new(super::keys::Keys::new(Arc::new(GatedKeys {
        inner: FakeKeys::publishing(&[(KID, TestKey::A)], 0),
        fetches: fetches.clone(),
        gate: gate.clone(),
    })));
    let callers: Vec<_> = (0..8)
        .map(|_| {
            let keys = keys.clone();
            tokio::spawn(async move { keys.key_for(KID).await.is_ok() })
        })
        .collect();
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    gate.notify_one();
    for caller in callers {
        assert!(caller.await.unwrap(), "every waiting caller got the key");
    }
    assert_eq!(
        fetches.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "one fetch served them all, though nothing is kept after it"
    );
}

#[tokio::test]
async fn a_cached_key_is_served_while_a_refresh_for_another_key_is_outstanding() {
    let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let gate = Arc::new(tokio::sync::Notify::new());
    let source = GatedKeys {
        inner: FakeKeys::publishing(&[(KID, TestKey::A)], 3600),
        fetches: fetches.clone(),
        gate: gate.clone(),
    };
    let clock = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let reader = clock.clone();
    let keys = Arc::new(super::keys::Keys::with_clock(
        Arc::new(source),
        Arc::new(move || reader.load(std::sync::atomic::Ordering::SeqCst)),
    ));
    gate.notify_one();
    keys.key_for(KID).await.unwrap();
    // A rotation lookup starts a refresh that waits at its gate.
    clock.store(61_000, std::sync::atomic::Ordering::SeqCst);
    let rotating = {
        let keys = keys.clone();
        tokio::spawn(async move { keys.key_for("kid-new").await })
    };
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert_eq!(fetches.load(std::sync::atomic::Ordering::SeqCst), 2);
    keys.key_for(KID)
        .await
        .expect("the fresh cached key needs no wait");
    gate.notify_one();
    assert!(rotating.await.unwrap().is_err());
}

#[tokio::test]
async fn a_document_with_no_usable_key_is_a_failed_refresh_that_keeps_the_old_keys() {
    let source = FakeKeys::publishing(&[(KID, TestKey::A)], 300);
    let (keys, clock) = clocked(&source);
    at(&keys, &clock, KID, 1000).await.unwrap();
    source.publish_document(r#"{"keys":[{"kid":"x","kty":"EC"}]}"#);
    assert!(matches!(
        at(&keys, &clock, "kid-b", 1100).await,
        Err(OAuthFailure::Malformed)
    ));
    at(&keys, &clock, KID, 1101)
        .await
        .expect("the keys that still verify are kept");
}

#[tokio::test]
async fn an_unusable_rsa_entry_is_dropped_and_never_hides_the_usable_entry_of_its_kid() {
    let published = key_source();
    let good = KeySource::fetch(&published).await.unwrap().body;
    let mut document: serde_json::Value = serde_json::from_slice(&good).unwrap();
    let good_entry = document["keys"][0].clone();
    let encode = |bytes: &[u8]| {
        base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, bytes)
    };
    let unusable = [
        // The right length, but every byte zero.
        (encode(&[0; 256]), "AQAB".to_owned()),
        // Leading zeros leave a modulus below the minimum size.
        (
            encode(&[[0; 200].as_slice(), &[0x81; 100]].concat()),
            "AQAB".to_owned(),
        ),
        // Two hundred and fifty-six bytes, but the top bit is clear: 2047 bits, below the
        // verifier's minimum.
        (
            encode(&[[0x7f].as_slice(), &[0x81; 255]].concat()),
            "AQAB".to_owned(),
        ),
        // An even modulus is no RSA modulus.
        (
            encode(&[[0x81; 255].as_slice(), &[0x80]].concat()),
            "AQAB".to_owned(),
        ),
        // The public exponent is one, or even.
        (good_entry["n"].as_str().unwrap().to_owned(), encode(&[1])),
        (good_entry["n"].as_str().unwrap().to_owned(), encode(&[2])),
    ];
    for (modulus, exponent) in unusable {
        let mut bad = good_entry.clone();
        bad["n"] = serde_json::json!(modulus);
        bad["e"] = serde_json::json!(exponent);
        document["keys"] = serde_json::json!([bad, good_entry]);
        let hostile = key_source();
        hostile.publish_document(&document.to_string());
        assert!(
            validate_token(&sign(&claims()), &hostile, false)
                .await
                .is_ok(),
            "the usable entry of the same kid still verifies"
        );
        // Alone, the unusable entry leaves nothing: the refresh fails and keeps the old keys.
        document["keys"] = serde_json::json!([bad]);
        hostile.publish_document(&document.to_string());
        assert!(
            validate_token(&sign(&claims()), &hostile, false)
                .await
                .is_err()
        );
    }
}
