use super::*;
#[test]
fn integration_request_ids_reuse_the_shared_otel_request_correlation() {
    use opentelemetry::{
        Context,
        trace::{SpanContext, SpanId, TraceContextExt, TraceFlags, TraceId, TraceState},
    };
    let context = Context::new().with_remote_span_context(SpanContext::new(
        TraceId::from_bytes([1; 16]),
        SpanId::from_bytes([2; 8]),
        TraceFlags::SAMPLED,
        true,
        TraceState::default(),
    ));
    let _scope = context.attach();
    assert_eq!(request_id(), "01".repeat(16));
}
#[test]
fn integration_cursors_are_account_endpoint_and_expiry_bound() {
    let peppers = Peppers::new(1, [7; 32], None).unwrap();
    let cursor = peppers.cursor(&[1; 16], "campaigns", TokenId([8; 16]), 100);
    assert_eq!(
        peppers.cursor_row(&[1; 16], "campaigns", &cursor, 101),
        Some(TokenId([8; 16]))
    );
    assert_eq!(
        peppers.cursor_row(&[2; 16], "campaigns", &cursor, 101),
        None
    );
    assert_eq!(
        peppers.cursor_row(&[1; 16], "play-sessions", &cursor, 101),
        None
    );
    assert_eq!(
        peppers.cursor_row(&[1; 16], "campaigns", &cursor, 86_400_100),
        None
    );
}
#[test]
fn integration_paging_and_rate_windows_reject_unbounded_input() {
    let peppers = Peppers::new(1, [7; 32], None).unwrap();
    assert!(
        Paging {
            limit: Some(101),
            cursor: None
        }
        .checked(&peppers, &[1; 16], "campaigns", 0, "req")
        .is_err()
    );
    let mut limits = Limits::default();
    for _ in 0..120 {
        assert!(limits.token([1; 16], [1; 16], 0).is_some());
    }
    assert!(!limits.token([1; 16], [1; 16], 0).is_some());
    assert!(limits.token([2; 16], [2; 16], 0).is_some());
    assert!(limits.token([1; 16], [1; 16], 60_000).is_some());
}

#[test]
fn integration_limits_hold_ten_concurrent_requests_and_six_hundred_per_account() {
    let mut limits = Limits::default();
    let mut permits = Vec::new();
    for _ in 0..10 {
        permits.push(limits.token([1; 16], [1; 16], 0).unwrap());
    }
    assert!(limits.token([1; 16], [1; 16], 0).is_none());
    drop(permits);
    assert!(limits.token([1; 16], [1; 16], 0).is_some());
    let mut limits = Limits::default();
    for token in 1..=5 {
        for _ in 0..120 {
            assert!(limits.token([token; 16], [1; 16], 0).is_some());
        }
    }
    assert!(limits.token([6; 16], [1; 16], 0).is_none());
}

#[test]
fn unauthenticated_and_single_token_floods_cannot_exhaust_global_budget() {
    let valid_token = PersonalToken::generate().unwrap().reveal();
    let mut headers = HeaderMap::new();
    assert_eq!(parse_bearer_header(&headers), None);
    headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Basic abc"));
    assert_eq!(parse_bearer_header(&headers), None);
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer not-a-pat"),
    );
    assert_eq!(parse_bearer_header(&headers), None);
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {valid_token}")).unwrap(),
    );
    assert_eq!(parse_bearer_header(&headers), Some(valid_token.as_str()));
    headers.append(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {valid_token}")).unwrap(),
    );
    assert_eq!(parse_bearer_header(&headers), None);

    let mut limits = Limits::default();
    let flood_ip: std::net::IpAddr = "192.0.2.1".parse().unwrap();
    for index in 0..2_000 {
        assert_eq!(limits.count_unauth(Some(flood_ip), 0), index < 120);
        assert_eq!(limits.count_unauth(None, 0), index < 120);
    }
    assert!(!limits.unauth_allowed(Some(flood_ip), 0));
    assert!(!limits.unauth_allowed(None, 0));

    // Unauthenticated floods must not burn any of the global PAT budget.
    for index in 0..2_000 {
        assert_eq!(limits.token([1; 16], [1; 16], 0).is_some(), index < 120);
    }
    // Single-token rejections above token_per_minute must not burn the global PAT budget either.
    for _ in 0..120 {
        assert!(limits.token([2; 16], [2; 16], 0).is_some());
    }
    // Global ceiling (1,200/min) is still enforced across distinct legitimate accounts/tokens.
    for account in 3..=10_u8 {
        for _ in 0..120 {
            assert!(limits.token([account; 16], [account; 16], 0).is_some());
        }
    }
    assert!(limits.token([11; 16], [11; 16], 0).is_none());
    // After the minute rolls over, both unauth and global windows recover.
    assert!(limits.unauth_allowed(Some(flood_ip), 60_000));
    assert!(limits.token([11; 16], [11; 16], 60_000).is_some());
}
