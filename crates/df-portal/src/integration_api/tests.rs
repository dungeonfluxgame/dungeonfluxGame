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

struct EmptyReads;

impl IntegrationReads for EmptyReads {
    async fn campaigns(
        &self,
        _account: df_types::AccountId,
        _after: Option<TokenId>,
        _limit: u32,
    ) -> Result<Page<CampaignSummary>, ReadFailure> {
        Ok(Page {
            rows: Vec::new(),
            next: None,
        })
    }

    async fn sessions(
        &self,
        _account: df_types::AccountId,
        _after: Option<TokenId>,
        _limit: u32,
    ) -> Result<Page<SessionSummary>, ReadFailure> {
        Ok(Page {
            rows: Vec::new(),
            next: None,
        })
    }

    async fn funding(
        &self,
        _account: df_types::AccountId,
    ) -> Result<FundingSummary, ReadFailure> {
        Ok(FundingSummary {
            purchased_available_micro_dollars: 0,
            promotional_available_micro_dollars: 0,
            allocated_micro_dollars: 0,
            reserved_micro_dollars: 0,
            trial_granted_micro_dollars: None,
            trial_remaining_micro_dollars: None,
        })
    }
}

#[test]
fn account_standing_reflects_suspension_and_status_truthfully() {
    let base = df_customer::AccountRecord {
        id: df_types::AccountId::from_bytes(&[1; 16]).unwrap(),
        email: None,
        is_verified: true,
        display_name: None,
        status: df_customer::AccountStatus::Active,
        credential_generation: 1,
        password_hash: None,
        created_at_ms: 1_000,
        delete_after_ms: None,
        is_suspended: false,
    };
    assert_eq!(account_standing(&base), "active");
    let mut suspended = base.clone();
    suspended.is_suspended = true;
    assert_eq!(account_standing(&suspended), "suspended");
    let mut closing = base;
    closing.status = df_customer::AccountStatus::Closing;
    assert_eq!(account_standing(&closing), "closing");
}

#[tokio::test]
async fn suspended_account_with_active_pat_is_rejected_on_integration_api() {
    use axum::body::Body;
    use axum::http::Request;
    use df_customer::integration::IssueToken;
    use tower::ServiceExt;

    let store = df_customer::fakes::MemoryAccountStore::new();
    let harness = df_customer::contract::Harness::start(store).await;
    let (staff, _) = harness.verified_account("staff@example.test").await;
    let (robin, _) = harness.verified_account("robin@example.test").await;
    let peppers = Arc::new(Peppers::new(1, [7; 32], None).unwrap());
    let issued = match harness
        .service
        .issue_personal_token(
            &robin,
            df_customer::Reauthentication::Password(df_customer::contract::PASSWORD),
            &peppers,
            "portal-cli",
            vec![Scope::Account],
            30,
        )
        .await
        .unwrap()
    {
        IssueToken::Issued(issued) => issued,
        IssueToken::Refused(other) => panic!("expected issued token, got {other:?}"),
    };
    let bearer = format!("Bearer {}", issued.secret.reveal());
    let app = router(
        harness.service.clone(),
        Arc::clone(&peppers),
        Arc::new(EmptyReads),
        RatePolicy::default(),
    );

    // Active account with valid PAT can read /api/v1/account.
    let ok = app
        .clone()
        .oneshot(
            Request::get("/api/v1/account")
                .header(header::AUTHORIZATION, &bearer)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);

    // Suspending the account immediately revokes Integration API access for its active PAT.
    let suspend_op = df_types::OperationId::from_bytes(&[0x72; 16]).unwrap();
    harness
        .service
        .staff_suspend(robin.account.id, suspend_op, staff.account.id, None)
        .await
        .unwrap();
    let rejected = app
        .clone()
        .oneshot(
            Request::get("/api/v1/account")
                .header(header::AUTHORIZATION, &bearer)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);
}
